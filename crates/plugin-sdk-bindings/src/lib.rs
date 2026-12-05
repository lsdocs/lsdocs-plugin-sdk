//! Value-based plugin handlers, for language bindings.
//!
//! Bindings (Python, Node) describe a plugin as a [`DynamicPlugin`]: a name,
//! a version, and handlers that take and return JSON-like [`Value`]s. This
//! crate turns that into an SDK [`Plugin`], so the handshake, dispatch,
//! capabilities, cancellation and shutdown all stay in Rust and behave the
//! same in every language.
//!
//! Handlers receive the request params as a value shaped like the protocol
//! schema (e.g. `{"source": ..., "text": ...}` for `parse`) and return the
//! result the same way. For convenience they may also return less:
//!
//! | Handler | May return instead of the full result |
//! |---|---|
//! | parse, apply | the document alone (an object with `children` but no `document`) |
//! | read | any value, taken as `data` |
//! | render | a string, taken as `output`, with `extension` set to the format |
//! | render_all | a list, taken as `files` |
//!
//! Hook handlers take `{"hook": <id>, "document": <document>}` (a project
//! hook only `{"hook": <id>}`) and return a map, or null for nothing:
//!
//! | Hook | Returns |
//! |---|---|
//! | document, writes no node kind | `{"metadata": {...}, "exports": {...}}` (a `null` metadata value removes the key); a `document` key is an error |
//! | document, writes a node kind or anything | the document (alone, or under `document`); `exports` may come with it |
//! | project | `{"exports", "documents", "files", "diagnostics", "dependencies"}` |
//!
//! `diagnostics` and `dependencies` may come with any of them. Which of
//! the first two a document hook is follows from its declaration's
//! `writes` (omitted counts as anything).
//!
//! Binary output (`output` of `render` and of each `render/transform/all` file) may be
//! a string or bytes; bindings pass bytes as a list of byte values.

use std::fmt;
use std::sync::Arc;

use lsdocs_plugin_sdk::doctree::Document;
use lsdocs_plugin_sdk::hooks::{
    DocumentOutput, InspectDocument, ProjectOutput, RewriteDocument, RunProject,
};
use lsdocs_plugin_sdk::protocol::{
    Defines, Diagnostic, HookDecl, OutputFile, ParseParams, ParseResult, ParseTransformEachParams,
    ParseTransformEachResult, RenderParams, RenderResult, RenderTransformAllParams,
    RenderTransformAllResult, RenderTransformEachParams, RenderTransformEachResult,
};
pub use lsdocs_plugin_sdk::{BoxFuture, Context, Event, Plugin};
// The bindings still describe plugins with the legacy transform API.
#[allow(deprecated)]
use lsdocs_plugin_sdk::{OutputFiles, Parser, PluginError, PluginResult, Renderer, Transformer};
use serde::Serialize;
use serde::de::DeserializeOwned;
pub use serde_json::Value;

/// A handler: params in, result out, or an error message.
pub type Handler =
    Arc<dyn Fn(Value, Context) -> BoxFuture<'static, Result<Value, String>> + Send + Sync>;

/// A plugin described by value-based handlers.
#[derive(Clone, Default)]
pub struct DynamicPlugin {
    /// Plugin name.
    pub name: String,
    /// Plugin version.
    pub version: String,
    /// Most requests handled at once; bindings to single-threaded runtimes
    /// (Python with the GIL, Node) should set 1.
    pub max_concurrency: Option<u32>,
    /// File extensions and the `parse` handler.
    pub parse: Option<(Vec<String>, Handler)>,
    /// The `parse/transform/each` handler; only used with `apply`.
    pub read: Option<Handler>,
    /// Node kinds selected and the `render/transform/each` handler.
    pub apply: Option<(Vec<String>, Handler)>,
    /// Output formats and the `render` handler.
    pub render: Option<(Vec<String>, Handler)>,
    /// The `render/transform/all` handler; only used with `render`.
    pub render_all: Option<Handler>,
    /// The settings files the plugin reads, relative to `.config/`, with
    /// `{name}` standing for its name in the project config
    /// (`lsdocs/{name}/settings.toml`). They are read at `initialize`; the
    /// settings are a map from each file (as resolved) to its text, or
    /// null if it is missing, for the plugin to parse in its own format.
    pub config_files: Vec<String>,
    /// The hooks, each with its declaration and handler; see the module
    /// docs for what a handler gets and returns. A document hook is an
    /// inspect hook (metadata and exports) unless its declaration writes
    /// a node kind or anything, then a rewrite hook (the document).
    pub hooks: Vec<(HookDecl, Handler)>,
    /// The node kinds, directives and roles the plugin defines.
    pub defines: Option<Defines>,
}

impl fmt::Debug for DynamicPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicPlugin")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("parse", &self.parse.as_ref().map(|(e, _)| e))
            .field("read", &self.read.is_some())
            .field("apply", &self.apply.as_ref().map(|(n, _)| n))
            .field("render", &self.render.as_ref().map(|(f, _)| f))
            .field("render_all", &self.render_all.is_some())
            .field("config_files", &self.config_files)
            .field(
                "hooks",
                &self.hooks.iter().map(|(d, _)| &d.id).collect::<Vec<_>>(),
            )
            .field("defines", &self.defines)
            .finish()
    }
}

impl DynamicPlugin {
    /// Builds the SDK plugin.
    pub fn into_plugin(self) -> Plugin {
        let mut plugin = Plugin::new(self.name, self.version);
        if !self.config_files.is_empty() {
            let templates = self.config_files;
            plugin = plugin.settings(move |config| read_config_files(config, &templates));
        }
        if let Some(n) = self.max_concurrency {
            plugin = plugin.max_concurrency(n);
        }
        if let Some((extensions, handler)) = self.parse {
            plugin = plugin.parser(DynParser {
                extensions,
                handler,
            });
        }
        if let Some((nodes, apply)) = self.apply {
            plugin = match self.read {
                Some(read) => plugin.transformer(Collecting(DynTransformer {
                    nodes,
                    read: Some(read),
                    apply,
                })),
                None => plugin.transformer(DynTransformer {
                    nodes,
                    read: None,
                    apply,
                }),
            };
        }
        for (decl, handler) in self.hooks {
            plugin = plugin.dynamic_hook(
                decl.clone(),
                DynHook {
                    id: decl.id,
                    handler,
                },
            );
        }
        if let Some(defines) = self.defines {
            plugin = plugin.defines(move |_| defines.clone());
        }
        plugin = match (self.render, self.render_all) {
            (Some((formats, handler)), Some(all)) => {
                plugin.renderer(AllRenderer(DynRenderer { formats, handler }, all))
            }
            (Some((formats, handler)), None) => plugin.renderer(DynRenderer { formats, handler }),
            // `render_all` alone: output files, no rendering.
            (None, Some(all)) => plugin.output_files(FilesOnly(all)),
            (None, None) => plugin,
        };
        plugin
    }
}

/// Reads the settings files `templates` name (see
/// [`DynamicPlugin::config_files`]) as text.
fn read_config_files(
    config: &lsdocs_plugin_sdk::protocol::ConfigInfo,
    templates: &[String],
) -> Result<lsdocs_plugin_sdk::config::Loaded, String> {
    let mut settings = serde_json::Map::new();
    let mut files = Vec::new();
    for template in templates {
        let relative = template.replace("{name}", &config.name);
        let path = std::path::Path::new(&config.dir).join(&relative);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => Value::String(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        settings.insert(relative.clone(), text);
        files.push(relative);
    }
    Ok(lsdocs_plugin_sdk::config::Loaded {
        settings: Value::Object(settings),
        files,
    })
}

/// Calls a handler with typed params and decodes its typed result, after
/// `normalize` has filled in any shorthand.
async fn call<P, R>(
    handler: &Handler,
    method: &str,
    params: &P,
    ctx: &Context,
    normalize: impl FnOnce(Value) -> Value,
) -> PluginResult<R>
where
    P: Serialize,
    R: DeserializeOwned,
{
    let params = serde_json::to_value(params)
        .map_err(|e| PluginError::new(format!("failed to encode {method} params: {e}")))?;
    let result = handler(params, ctx.clone())
        .await
        .map_err(PluginError::new)?;
    serde_json::from_value(normalize(result))
        .map_err(|e| PluginError::new(format!("invalid {method} result: {e}")))
}

/// Wraps a bare document as `{"document": ...}`.
fn wrap_document(value: Value) -> Value {
    match &value {
        Value::Object(map) if !map.contains_key("document") && map.contains_key("children") => {
            serde_json::json!({ "document": value })
        }
        _ => value,
    }
}

struct DynParser {
    extensions: Vec<String>,
    handler: Handler,
}

impl Parser for DynParser {
    fn extensions(&self) -> Vec<String> {
        self.extensions.clone()
    }

    async fn parse(&self, params: ParseParams, ctx: &Context) -> PluginResult<ParseResult> {
        let source = params.source.clone();
        call(&self.handler, "parse", &params, ctx, |v| {
            let mut v = wrap_document(v);
            // The document's source defaults to the file being parsed.
            if let Some(doc) = v.get_mut("document").and_then(Value::as_object_mut) {
                doc.entry("source").or_insert(Value::String(source));
            }
            v
        })
        .await
    }
}

struct DynTransformer {
    nodes: Vec<String>,
    read: Option<Handler>,
    apply: Handler,
}

impl DynTransformer {
    async fn do_read(
        &self,
        params: ParseTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<ParseTransformEachResult> {
        let Some(handler) = &self.read else {
            return Ok(ParseTransformEachResult::default());
        };
        call(
            handler,
            "parse/transform/each",
            &params,
            ctx,
            |v| match &v {
                Value::Object(map) if map.contains_key("data") => v,
                _ => serde_json::json!({ "data": v }),
            },
        )
        .await
    }

    async fn do_apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformEachResult> {
        call(
            &self.apply,
            "render/transform/each",
            &params,
            ctx,
            wrap_document,
        )
        .await
    }
}

#[allow(deprecated)]
impl Transformer for DynTransformer {
    fn nodes(&self) -> Vec<String> {
        self.nodes.clone()
    }

    async fn apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformEachResult> {
        self.do_apply(params, ctx).await
    }
}

/// A transformer that answers `parse/transform/each`. `Transformer::READS` is a
/// constant, so reading and non-reading handlers need distinct types.
struct Collecting(DynTransformer);

#[allow(deprecated)]
impl Transformer for Collecting {
    const READS: bool = true;

    fn nodes(&self) -> Vec<String> {
        self.0.nodes.clone()
    }

    async fn read(
        &self,
        params: ParseTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<ParseTransformEachResult> {
        self.0.do_read(params, ctx).await
    }

    async fn apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformEachResult> {
        self.0.do_apply(params, ctx).await
    }
}

struct DynRenderer {
    formats: Vec<String>,
    handler: Handler,
}

impl Renderer for DynRenderer {
    fn formats(&self) -> Vec<String> {
        self.formats.clone()
    }

    async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
        let format = params.format.clone();
        call(&self.handler, "render", &params, ctx, |v| match v {
            Value::String(output) => serde_json::json!({ "output": output, "extension": format }),
            Value::Object(mut map) => {
                map.entry("extension").or_insert(Value::String(format));
                Value::Object(map)
            }
            other => other,
        })
        .await
    }
}

/// A `render_all` handler without a renderer: [`OutputFiles`].
struct FilesOnly(Handler);

#[allow(deprecated)]
impl OutputFiles for FilesOnly {
    async fn files(
        &self,
        params: RenderTransformAllParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformAllResult> {
        call(&self.0, "render/transform/all", &params, ctx, |v| match v {
            Value::Array(files) => serde_json::json!({ "files": files }),
            Value::Null => serde_json::json!({}),
            other => other,
        })
        .await
    }
}

/// A renderer that also handles `render/transform/all`. `Renderer::RENDERS_ALL` is a
/// constant, so it needs its own type, like [`Collecting`].
struct AllRenderer(DynRenderer, Handler);

impl Renderer for AllRenderer {
    const RENDERS_ALL: bool = true;

    fn formats(&self) -> Vec<String> {
        self.0.formats()
    }

    async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
        self.0.render(params, ctx).await
    }

    async fn render_all(
        &self,
        params: RenderTransformAllParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformAllResult> {
        call(&self.1, "render/transform/all", &params, ctx, |v| match v {
            Value::Array(files) => serde_json::json!({ "files": files }),
            Value::Null => serde_json::json!({}),
            other => other,
        })
        .await
    }
}

/// A hook's handler: runs the value handler and applies what it returns.
struct DynHook {
    id: String,
    handler: Handler,
}

/// The keys every hook result may carry besides its own.
const COMMON: [&str; 2] = ["diagnostics", "dependencies"];

impl DynHook {
    async fn run(
        &self,
        params: Value,
        ctx: &Context,
    ) -> PluginResult<serde_json::Map<String, Value>> {
        let result = (self.handler)(params, ctx.clone())
            .await
            .map_err(PluginError::new)?;
        match result {
            Value::Null => Ok(serde_json::Map::new()),
            Value::Object(map) => Ok(map),
            other => Err(PluginError::new(format!(
                "hook `{}` returned {}, not a map",
                self.id,
                kind_of(&other)
            ))),
        }
    }

    /// Fails if `map` has a key other than `allowed` and the common ones.
    fn check_keys(
        &self,
        map: &serde_json::Map<String, Value>,
        allowed: &[&str],
    ) -> PluginResult<()> {
        match map
            .keys()
            .find(|k| !allowed.contains(&k.as_str()) && !COMMON.contains(&k.as_str()))
        {
            Some(key) => Err(PluginError::new(format!(
                "hook `{}` returned the unknown key `{key}` (expected {})",
                self.id,
                allowed.join(", ")
            ))),
            None => Ok(()),
        }
    }

    fn field<T: DeserializeOwned>(
        &self,
        map: &mut serde_json::Map<String, Value>,
        key: &str,
    ) -> PluginResult<Option<T>> {
        map.remove(key)
            .filter(|v| !v.is_null())
            .map(|v| {
                serde_json::from_value(v).map_err(|e| {
                    PluginError::new(format!(
                        "hook `{}` returned an invalid `{key}`: {e}",
                        self.id
                    ))
                })
            })
            .transpose()
    }

    fn exports(
        &self,
        map: &mut serde_json::Map<String, Value>,
        mut export: impl FnMut(&str, Value) -> PluginResult<()>,
    ) -> PluginResult<()> {
        if let Some(exports) = self.field::<serde_json::Map<String, Value>>(map, "exports")? {
            for (name, value) in exports {
                export(&name, value)?;
            }
        }
        Ok(())
    }
}

fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "a map",
    }
}

impl InspectDocument for DynHook {
    async fn run(
        &self,
        doc: &Document,
        out: &mut DocumentOutput,
        ctx: &Context,
    ) -> PluginResult<()> {
        let params = serde_json::json!({ "hook": self.id, "document": doc });
        let mut map = DynHook::run(self, params, ctx).await?;
        if map.contains_key("document") || map.contains_key("children") {
            return Err(PluginError::new(format!(
                "hook `{}` writes no node kind, so it cannot return a document; return `metadata` and `exports`, or declare the nodes it writes",
                self.id
            )));
        }
        self.check_keys(&map, &["metadata", "exports"])?;
        if let Some(metadata) =
            self.field::<serde_json::Map<String, Value>>(&mut map, "metadata")?
        {
            for (key, value) in metadata {
                out.set_metadata(&key, value)?;
            }
        }
        self.exports(&mut map, |name, value| out.export_value(name, value))?;
        let (diagnostics, dependencies) = self.common(&mut map)?;
        diagnostics.into_iter().for_each(|d| out.diagnostic(d));
        dependencies.into_iter().for_each(|p| out.depends_on(p));
        Ok(())
    }
}

impl RewriteDocument for DynHook {
    async fn run(
        &self,
        doc: &mut Document,
        out: &mut DocumentOutput<lsdocs_plugin_sdk::Rewrite>,
        ctx: &Context,
    ) -> PluginResult<()> {
        let params = serde_json::json!({ "hook": self.id, "document": doc });
        let mut map = DynHook::run(self, params, ctx).await?;
        // The bare document is shorthand for `{"document": ...}`.
        if !map.contains_key("document") && map.contains_key("children") {
            let bare = Value::Object(std::mem::take(&mut map));
            map.insert("document".into(), bare);
        }
        self.check_keys(&map, &["document", "exports"])?;
        if let Some(mut new) = self.field::<Value>(&mut map, "document")? {
            if let Some(o) = new.as_object_mut() {
                o.entry("source")
                    .or_insert(Value::String(doc.source.clone()));
            }
            *doc = serde_json::from_value(new).map_err(|e| {
                PluginError::new(format!(
                    "hook `{}` returned an invalid document: {e}",
                    self.id
                ))
            })?;
        }
        self.exports(&mut map, |name, value| out.export_value(name, value))?;
        let (diagnostics, dependencies) = self.common(&mut map)?;
        diagnostics.into_iter().for_each(|d| out.diagnostic(d));
        dependencies.into_iter().for_each(|p| out.depends_on(p));
        Ok(())
    }
}

impl RunProject for DynHook {
    async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
        let params = serde_json::json!({ "hook": self.id });
        let mut map = DynHook::run(self, params, ctx).await?;
        self.check_keys(&map, &["exports", "documents", "files"])?;
        self.exports(&mut map, |name, value| out.export_value(name, value))?;
        for document in self
            .field::<Vec<Document>>(&mut map, "documents")?
            .unwrap_or_default()
        {
            out.document(document);
        }
        for file in self
            .field::<Vec<OutputFile>>(&mut map, "files")?
            .unwrap_or_default()
        {
            out.file(file);
        }
        let (diagnostics, dependencies) = self.common(&mut map)?;
        diagnostics.into_iter().for_each(|d| out.diagnostic(d));
        dependencies.into_iter().for_each(|p| out.depends_on(p));
        Ok(())
    }
}

impl DynHook {
    /// Takes `diagnostics` and `dependencies`.
    fn common(
        &self,
        map: &mut serde_json::Map<String, Value>,
    ) -> PluginResult<(Vec<Diagnostic>, Vec<String>)> {
        Ok((
            self.field(map, "diagnostics")?.unwrap_or_default(),
            self.field(map, "dependencies")?.unwrap_or_default(),
        ))
    }
}

/// Builds a [`Handler`] from a synchronous closure. Useful for tests and
/// for bindings whose calls are synchronous.
pub fn handler<F>(f: F) -> Handler
where
    F: Fn(Value, Context) -> Result<Value, String> + Send + Sync + 'static,
{
    let f = Arc::new(f);
    Arc::new(move |value, ctx| {
        let f = f.clone();
        Box::pin(async move { f(value, ctx) })
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use lsdocs_plugin_sdk::doctree::{Document, text};
    use lsdocs_plugin_sdk::protocol::{InitializeParams, SiteInfo};
    use lsdocs_plugin_sdk::{BoxFuture as Fut, EventSink};
    use serde_json::json;

    struct Ignore;
    impl EventSink for Ignore {
        fn send(&self, _event: Event) -> Fut<'_, ()> {
            Box::pin(async {})
        }
    }

    fn ctx() -> Context {
        Context::new(
            Arc::new(Ignore),
            &lsdocs_plugin_sdk::Setup::with_settings(
                InitializeParams {
                    site: SiteInfo {
                        title: Some("T".into()),
                        ..SiteInfo::default()
                    },
                    ..InitializeParams::default()
                },
                serde_json::Value::Null,
            ),
        )
    }

    fn doc() -> Document {
        let mut doc = Document::new("a.txt");
        doc.children.push(text("hi"));
        doc
    }

    fn sample() -> DynamicPlugin {
        DynamicPlugin {
            name: "dyn".into(),
            version: "1.0.0".into(),
            max_concurrency: Some(1),
            config_files: Vec::new(),
            parse: Some((
                vec!["txt".into()],
                // Returns just a document, without `source`.
                handler(|params, _| {
                    Ok(json!({"children": [{"type": "text", "value": params["text"]}]}))
                }),
            )),
            read: Some(handler(|params, _| {
                Ok(json!(
                    params["document"]["children"].as_array().unwrap().len()
                ))
            })),
            apply: Some((
                vec!["text".into()],
                handler(|params, _| {
                    let mut doc = params["document"].clone();
                    doc["children"][0]["value"] = json!(params["collected"].to_string());
                    Ok(json!({"document": doc}))
                }),
            )),
            render: Some((
                vec!["txt".into()],
                handler(|params, ctx| {
                    Ok(json!(format!(
                        "{}: {}",
                        ctx.site().title.as_deref().unwrap_or(""),
                        params["document"]["children"][0]["value"].as_str().unwrap()
                    )))
                }),
            )),
            render_all: None,
            hooks: Vec::new(),
            defines: None,
        }
    }

    fn decl(json: Value) -> HookDecl {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn config_files_are_read_as_text() {
        let dir = std::env::temp_dir().join(format!("lsdocs-dyn-config-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("acme/t")).unwrap();
        std::fs::write(dir.join("acme/t/a.toml"), "x = 1\n").unwrap();
        let plugin = DynamicPlugin {
            config_files: vec!["acme/{name}/a.toml".into(), "acme/{name}/b.ini".into()],
            ..sample()
        }
        .into_plugin();
        let params = InitializeParams {
            config: lsdocs_plugin_sdk::protocol::ConfigInfo {
                dir: dir.to_string_lossy().into_owned(),
                name: "t".into(),
            },
            ..InitializeParams::default()
        };
        let setup = plugin.setup(&params).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            setup.settings,
            json!({"acme/t/a.toml": "x = 1\n", "acme/t/b.ini": null})
        );
        assert_eq!(setup.config_files, ["acme/t/a.toml", "acme/t/b.ini"]);
    }

    #[test]
    fn capabilities_come_from_the_handlers() {
        let ids = |caps: &lsdocs_plugin_sdk::protocol::Capabilities| {
            caps.hooks.iter().map(|h| h.id.clone()).collect::<Vec<_>>()
        };
        let caps = sample().into_plugin().capabilities();
        assert_eq!(caps.parse.as_ref().unwrap().extensions, ["txt"]);
        assert_eq!(ids(&caps), ["read", "conclude", "apply"]);
        assert_eq!(caps.hooks[2].node_filter(), ["text"]);
        assert_eq!(caps.render.unwrap().formats, ["txt"]);
        assert_eq!(caps.max_concurrency, Some(1));

        let no_read = DynamicPlugin {
            read: None,
            ..sample()
        };
        assert_eq!(ids(&no_read.into_plugin().capabilities()), ["apply"]);
    }

    #[tokio::test]
    async fn render_data_passes_through() {
        let plugin = DynamicPlugin {
            render: Some((
                vec!["txt".into()],
                handler(|_, _| Ok(json!({"output": "x", "data": {"words": 1}}))),
            )),
            render_all: Some(handler(|params, _| {
                let data = params["pages"][0]["data"].to_string();
                Ok(json!([{"path": "data.txt", "output": data}]))
            })),
            ..sample()
        }
        .into_plugin();
        let ctx = ctx();
        let rendered = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: "txt".into(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(rendered.data, json!({"words": 1}));
        let result = plugin
            .render_all(
                RenderTransformAllParams {
                    format: "txt".into(),
                    pages: vec![lsdocs_plugin_sdk::protocol::RenderedPage {
                        data: rendered.data,
                        ..Default::default()
                    }],
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(result.files[0].output, br#"{"words":1}"#);
    }

    #[tokio::test]
    async fn render_all_without_render_is_output_files() {
        let plugin = DynamicPlugin {
            render: None,
            render_all: Some(handler(|_, _| {
                Ok(json!([{"path": "objects.inv", "output": "x"}]))
            })),
            ..sample()
        }
        .into_plugin();
        let caps = plugin.capabilities();
        assert!(caps.render.is_none());
        assert!(caps.hooks.iter().any(|h| h.id == "files"));
        let result = plugin
            .render_all(RenderTransformAllParams::default(), &ctx())
            .await
            .unwrap();
        assert_eq!(result.files[0].path, "objects.inv");
    }

    #[tokio::test]
    async fn render_all_handlers() {
        use lsdocs_plugin_sdk::protocol::RenderedPage;
        let plugin = DynamicPlugin {
            render_all: Some(handler(|params, _| {
                let count = params["pages"].as_array().map_or(0, Vec::len);
                // A bare list of files; one as text, one as bytes.
                Ok(json!([
                    {"path": "pages.txt", "output": format!("{count} pages")},
                    {"path": "raw.bin", "output": [0, 255]},
                ]))
            })),
            ..sample()
        };
        let plugin = plugin.into_plugin();
        let has_files = |p: &Plugin| p.capabilities().hooks.iter().any(|h| h.id == "files");
        assert!(has_files(&plugin));
        assert!(!has_files(&sample().into_plugin()));
        let result = plugin
            .render_all(
                RenderTransformAllParams {
                    format: "txt".into(),
                    pages: vec![RenderedPage {
                        source: "a.txt".into(),
                        path: "a.txt".into(),
                        ..RenderedPage::default()
                    }],
                },
                &ctx(),
            )
            .await
            .unwrap();
        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].path, "pages.txt");
        assert_eq!(result.files[0].output, b"1 pages");
        assert_eq!(result.files[1].output, [0, 255]);
    }

    #[tokio::test]
    async fn handlers_run_with_shorthand_results() {
        let plugin = sample().into_plugin();
        let ctx = ctx();

        let parsed = plugin
            .parse(
                ParseParams {
                    source: "a.txt".into(),
                    text: "hello".into(),
                    ..ParseParams::default()
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(parsed.document.source, "a.txt", "source is filled in");
        assert_eq!(parsed.document.children, [text("hello")]);

        let collected = plugin
            .read(ParseTransformEachParams { document: doc() }, &ctx)
            .await
            .unwrap();
        assert_eq!(collected.data, json!(1));

        let applied = plugin
            .apply(
                RenderTransformEachParams {
                    document: doc(),
                    collected: json!({"a.txt": 1}),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(applied.document.children, [text(r#"{"a.txt":1}"#)]);

        let rendered = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: "txt".into(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(rendered.output, b"T: hi");
        assert_eq!(rendered.extension, "txt");
    }

    #[tokio::test]
    async fn bad_results_and_handler_errors_are_reported() {
        let plugin = DynamicPlugin {
            parse: Some((
                vec!["txt".into()],
                handler(|_, _| Ok(json!({"document": 5}))),
            )),
            render: Some((vec!["txt".into()], handler(|_, _| Err("boom".into())))),
            ..sample()
        }
        .into_plugin();
        let ctx = ctx();
        let err = plugin
            .parse(
                ParseParams {
                    source: "a.txt".into(),
                    text: String::new(),
                    ..ParseParams::default()
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.message().starts_with("invalid parse result:"), "{err}");
        let err = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: "txt".into(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.message(), "boom");
    }

    fn hooked() -> Plugin {
        DynamicPlugin {
            hooks: vec![
                (
                    decl(json!({"id": "toc", "scope": "document", "stage": "decorate",
                        "reads": [{"node": "heading"}], "writes": [{"metadata": "toc"}, {"export": "toc"}]})),
                    handler(|params, _| {
                        assert_eq!(params["hook"], "toc");
                        Ok(json!({"metadata": {"toc": [1]}, "exports": {"toc": 1},
                            "dependencies": ["a.txt"]}))
                    }),
                ),
                (
                    decl(json!({"id": "bad", "scope": "document", "stage": "decorate",
                        "writes": [{"metadata": "x"}]})),
                    handler(|params, _| Ok(params["document"].clone())),
                ),
                (
                    decl(json!({"id": "shout", "scope": "document", "stage": "structure",
                        "writes": [{"node": "text"}]})),
                    // The bare document.
                    handler(|_, _| Ok(json!({"children": [{"type": "text", "value": "HI"}]}))),
                ),
                (
                    decl(json!({"id": "all", "scope": "project", "stage": "resolve",
                        "reads": [{"export": "toc"}], "writes": [{"export": "all"}]})),
                    handler(|params, ctx| {
                        assert_eq!(params, json!({"hook": "all"}));
                        let toc = ctx.read_value("toc").map_err(|e| e.to_string())?;
                        Ok(json!({"exports": {"all": *toc}}))
                    }),
                ),
            ],
            defines: Some(Defines {
                nodes: vec![lsdocs_plugin_sdk::protocol::NodeDefinition {
                    name: "custom:x".into(),
                    is_override: false,
                }],
                ..Defines::default()
            }),
            ..sample()
        }
        .into_plugin()
    }

    #[tokio::test]
    async fn hooks_are_declared_and_run_by_what_they_write() {
        use lsdocs_plugin_sdk::protocol::{ExportParams, HookDocumentParams, HookProjectParams};
        let plugin = hooked();
        let caps = plugin.capabilities();
        let ids: Vec<_> = caps.hooks.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            ["read", "conclude", "apply", "toc", "bad", "shout", "all"]
        );
        let ctx = ctx();
        let run = |hook: &str| HookDocumentParams {
            hook: hook.into(),
            document: doc(),
        };
        let toc = plugin.hook_document(run("toc"), &ctx).await.unwrap();
        assert!(toc.document.is_none());
        assert_eq!(toc.metadata.unwrap()["toc"], json!([1]));
        assert_eq!(toc.exports["toc"], json!(1));
        assert_eq!(toc.dependencies, ["a.txt"]);

        // An inspect hook cannot return a document, and the error names it.
        let err = plugin.hook_document(run("bad"), &ctx).await.unwrap_err();
        assert!(err.message().contains("`bad`"), "{err}");
        assert!(err.message().contains("cannot return a document"), "{err}");

        // Writing a node kind makes it a rewrite hook; a bare document is fine.
        let shout = plugin.hook_document(run("shout"), &ctx).await.unwrap();
        assert_eq!(shout.document.unwrap().children, [text("HI")]);

        // Project hooks read delivered exports.
        plugin
            .export(
                ExportParams {
                    name: "toc".into(),
                    value: json!({"a.txt": 1}),
                },
                &ctx,
            )
            .await
            .unwrap();
        let all = plugin
            .hook_project(HookProjectParams { hook: "all".into() }, &ctx)
            .await
            .unwrap();
        assert_eq!(all.exports["all"], json!({"a.txt": 1}));
        let setup = plugin.setup(&InitializeParams::default()).unwrap();
        assert_eq!(
            plugin.capabilities_for(&setup).defines.nodes[0].name,
            "custom:x"
        );
    }
}

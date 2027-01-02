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
//! | parse | the document alone (an object with `children` but no `document`) |
//! | render | a string, taken as `output`, with `extension` set to the format |
//!
//! Hook handlers take `{"hook": <id>, "document": <document>}` (a project
//! hook only `{"hook": <id>}`) and return a map, or null for nothing:
//!
//! | Hook | Returns |
//! |---|---|
//! | document, writes no node kind | `{"metadata": {...}, "entries": {...}}` (a `null` metadata value removes the key); a `document` key is an error |
//! | document, writes a node kind | the document (alone, or under `document`); `entries` may come with it |
//! | project | `{"entries", "documents"}` |
//!
//! The handler of a drawing (see [`DynamicPlugin::draws`]) gets `{"node",
//! "format", "source"}` and returns what stands for the node: a list whose
//! items are nodes, or strings of the format's markup; null if the plugin
//! does not draw this one; or `{"nodes", "files", "diagnostics",
//! "dependencies"}`, with that list and what comes with it.
//!
//! `diagnostics` and `dependencies` may come with any of them, and a
//! renderer's result may carry `entries` too. `entries` maps each
//! collection the hook declares in its `writes` to a list of values. Which
//! of the first two a document hook is follows from its declaration's
//! `writes`. A declaration must give `reads` and `writes` (empty lists for
//! nothing); [`hook_decl`] checks one.
//!
//! Binary output (`output` of `render`) may be a string or bytes; bindings
//! pass bytes as a list of byte values. A file entry's content is
//! `{"stash": path}` (see [`stash_write`]) or `{"bytes": [...]}`.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use lsdocs_plugin_sdk::doctree::{Custom, Document, Node};
use lsdocs_plugin_sdk::draw::{Draw, Drawing};
use lsdocs_plugin_sdk::hooks::{
    DocumentOutput, InspectDocument, ProjectOutput, RewriteDocument, RunProject,
};
use lsdocs_plugin_sdk::protocol::{
    Builtins, CollectionParams, CommandSpec, Data, Defines, Diagnostic, Entry, FileEntry,
    FormatInfo, HookDecl, ParseParams, ParseResult, RenderFormat, RenderParams, RenderResult,
};
pub use lsdocs_plugin_sdk::{BoxFuture, Context, Event, Plugin};
use lsdocs_plugin_sdk::{CommandHandler, Parser, PluginError, PluginResult, Renderer, Setup};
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
    /// The directives and roles the parser builds in.
    pub builtins: Builtins,
    /// Output formats and the `render` handler.
    pub render: Option<(Vec<RenderFormat>, Handler)>,
    /// The collections the renderer reads (complete before it renders).
    pub render_reads: Vec<Data>,
    /// The collections the renderer writes entries to.
    pub render_writes: Vec<Data>,
    /// The node kinds (`"custom:button"`) the renderer draws itself,
    /// though their plugins do too.
    pub render_draws: Vec<String>,
    /// The settings files the plugin reads, relative to `.config/`, with
    /// `{name}` standing for its name in the project config
    /// (`lsdocs/{name}/settings.toml`). They are read at `initialize`; the
    /// settings are a map from each file (as resolved) to its text, or
    /// null if it is missing, for the plugin to parse in its own format.
    pub config_files: Vec<String>,
    /// The hooks, each with its declaration and handler; see the module
    /// docs for what a handler gets and returns. A document hook is an
    /// inspect hook (metadata and entries) unless its declaration writes
    /// a node kind, then a rewrite hook (the document).
    pub hooks: Vec<(HookDecl, Handler)>,
    /// The node kinds, directives and roles the plugin defines.
    pub defines: Option<Defines>,
    /// What the plugin draws (see [`Plugin::draw`]): a kind it defines
    /// (without `custom:`), the markups it draws it in, and the handler.
    pub draws: Vec<(String, Vec<String>, Handler)>,
    /// The commands, each with its name and summary and its handler
    /// (see [`Plugin::command`](lsdocs_plugin_sdk::Plugin::command)).
    pub commands: Vec<(CommandSpec, Arc<dyn CommandHandler>)>,
}

/// A shared command handler, as [`Plugin::command`](lsdocs_plugin_sdk::Plugin::command)
/// takes one.
struct SharedCommand(Arc<dyn CommandHandler>);

impl CommandHandler for SharedCommand {
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32 {
        self.0.run(args, cwd, ctx)
    }
}

impl fmt::Debug for DynamicPlugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicPlugin")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("parse", &self.parse.as_ref().map(|(e, _)| e))
            .field("builtins", &self.builtins)
            .field("render", &self.render.as_ref().map(|(f, _)| f))
            .field("render_draws", &self.render_draws)
            .field("render_reads", &self.render_reads)
            .field("render_writes", &self.render_writes)
            .field("config_files", &self.config_files)
            .field(
                "hooks",
                &self.hooks.iter().map(|(d, _)| &d.id).collect::<Vec<_>>(),
            )
            .field("defines", &self.defines)
            .field(
                "draws",
                &self
                    .draws
                    .iter()
                    .map(|(k, m, _)| (k, m))
                    .collect::<Vec<_>>(),
            )
            .field(
                "commands",
                &self
                    .commands
                    .iter()
                    .map(|(c, _)| &c.name)
                    .collect::<Vec<_>>(),
            )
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
                builtins: self.builtins,
                handler,
            });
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
        for (kind, markups, handler) in self.draws {
            let markups: Vec<&str> = markups.iter().map(String::as_str).collect();
            plugin = plugin.draw(&kind, &markups, DynDraw { handler });
        }
        if let Some((formats, handler)) = self.render {
            plugin = plugin.renderer(DynRenderer {
                formats,
                reads: self.render_reads,
                writes: self.render_writes,
                draws: self.render_draws,
                handler,
            });
        }
        for (spec, handler) in self.commands {
            let handler = SharedCommand(handler);
            plugin = if spec.each {
                plugin.command_for_each(spec.name, spec.summary, handler)
            } else {
                plugin.command(spec.name, spec.summary, handler)
            };
        }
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
    builtins: Builtins,
    handler: Handler,
}

impl Parser for DynParser {
    fn extensions(&self) -> Vec<String> {
        self.extensions.clone()
    }

    fn builtins(&self) -> Builtins {
        self.builtins.clone()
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

struct DynRenderer {
    formats: Vec<RenderFormat>,
    reads: Vec<Data>,
    writes: Vec<Data>,
    draws: Vec<String>,
    handler: Handler,
}

impl Renderer for DynRenderer {
    fn formats(&self) -> Vec<RenderFormat> {
        self.formats.clone()
    }

    fn draws_itself(&self, _ctx: &Context) -> Vec<String> {
        self.draws.clone()
    }

    fn reads(&self) -> Vec<Data> {
        self.reads.clone()
    }

    fn writes(&self) -> Vec<Data> {
        self.writes.clone()
    }

    async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
        let format = params.format.name.clone();
        let result: RenderResult = call(&self.handler, "render", &params, ctx, |v| match v {
            Value::String(output) => serde_json::json!({ "output": output, "extension": format }),
            Value::Object(mut map) => {
                map.entry("extension").or_insert(Value::String(format));
                Value::Object(map)
            }
            other => other,
        })
        .await?;
        let declared = collections_read(&self.writes);
        if let Some(name) = result.entries.keys().find(|n| !declared.contains(n)) {
            return Err(PluginError::new(format!(
                "the renderer added entries to `{name}`, which it does not declare in its writes"
            )));
        }
        Ok(result)
    }
}

struct DynDraw {
    handler: Handler,
}

/// What a drawing's handler returned.
#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Drawn {
    nodes: Option<Vec<Value>>,
    files: Vec<FileEntry>,
    diagnostics: Vec<Diagnostic>,
    dependencies: Vec<String>,
}

impl Draw for DynDraw {
    async fn draw(
        &self,
        node: &Custom,
        out: &mut Drawing,
        ctx: &Context,
    ) -> PluginResult<Option<Vec<Node>>> {
        let params = serde_json::json!({
            "node": Node::Custom(node.clone()),
            "format": out.format(),
            "source": out.source(),
        });
        let drawn: Drawn = call(&self.handler, "draw", &params, ctx, |v| match v {
            Value::Null => serde_json::json!({}),
            list @ Value::Array(_) => serde_json::json!({ "nodes": list }),
            other => other,
        })
        .await?;
        drawn.files.into_iter().for_each(|f| out.file(f));
        drawn
            .diagnostics
            .into_iter()
            .for_each(|d| out.diagnostic(d));
        drawn
            .dependencies
            .into_iter()
            .for_each(|d| out.depends_on(d));
        let Some(nodes) = drawn.nodes else {
            return Ok(None);
        };
        nodes
            .into_iter()
            .map(|node| match node {
                Value::String(text) => Ok(out.raw(text)),
                node => serde_json::from_value(node).map_err(|e| {
                    PluginError::new(format!("a drawing returned an invalid node: {e}"))
                }),
            })
            .collect::<PluginResult<_>>()
            .map(Some)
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

    /// Takes `entries`, a map from collection name to a list of values,
    /// and hands each value to `add`.
    fn entries(
        &self,
        map: &mut serde_json::Map<String, Value>,
        mut add: impl FnMut(&str, Value) -> PluginResult<()>,
    ) -> PluginResult<()> {
        if let Some(entries) = self.field::<serde_json::Map<String, Value>>(map, "entries")? {
            for (name, values) in entries {
                let Value::Array(values) = values else {
                    return Err(PluginError::new(format!(
                        "hook `{}` returned entries for `{name}` that are {}, not a list",
                        self.id,
                        kind_of(&values)
                    )));
                };
                for value in values {
                    add(&name, value)?;
                }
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
                "hook `{}` writes no node kind, so it cannot return a document; return `metadata` and `entries`, or declare the nodes it writes",
                self.id
            )));
        }
        self.check_keys(&map, &["metadata", "entries"])?;
        if let Some(metadata) =
            self.field::<serde_json::Map<String, Value>>(&mut map, "metadata")?
        {
            for (key, value) in metadata {
                out.set_metadata(&key, value)?;
            }
        }
        self.entries(&mut map, |name, value| out.add_value(name, value))?;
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
        self.check_keys(&map, &["document", "entries"])?;
        if let Some(mut new) = self.field::<Value>(&mut map, "document")? {
            if let Some(o) = new.as_object_mut() {
                o.entry("source")
                    .or_insert(Value::String(doc.source.clone()));
                // The spans of the nodes it kept point into them.
                o.entry("sources")
                    .or_insert_with(|| serde_json::json!(doc.sources));
            }
            *doc = serde_json::from_value(new).map_err(|e| {
                PluginError::new(format!(
                    "hook `{}` returned an invalid document: {e}",
                    self.id
                ))
            })?;
        }
        self.entries(&mut map, |name, value| out.add_value(name, value))?;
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
        self.check_keys(&map, &["entries", "documents"])?;
        self.entries(&mut map, |name, value| out.add_value(name, value))?;
        for document in self
            .field::<Vec<Document>>(&mut map, "documents")?
            .unwrap_or_default()
        {
            out.document(document);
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

/// Reads a hook declaration given as a value (as a binding builds it):
/// fails, naming the hook, if `reads` or `writes` is missing or not a list,
/// or if an item in them is malformed.
pub fn hook_decl(value: Value) -> Result<HookDecl, String> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map_or_else(|| "?".to_owned(), str::to_owned);
    for key in ["before", "after"] {
        if value.get(key).is_some() {
            return Err(format!(
                "hook `{id}`: `{key}` was removed in protocol 1.0-rc.5; use `priority` to order hooks within a stage"
            ));
        }
    }
    for key in ["reads", "writes"] {
        match value.get(key) {
            Some(Value::Array(_)) => {}
            None | Some(Value::Null) => {
                return Err(format!(
                    "hook `{id}` must declare `{key}` (an empty list if it {key} nothing)"
                ));
            }
            Some(other) => {
                return Err(format!(
                    "hook `{id}`: `{key}` is {}, not a list",
                    kind_of(other)
                ));
            }
        }
    }
    let decl: HookDecl = serde_json::from_value(value)
        .map_err(|e| format!("hook `{id}`: invalid declaration: {e}"))?;
    lsdocs_plugin_sdk::hooks::check_decl(&decl)?;
    Ok(decl)
}

/// Checks one data item given as a value (e.g. `{"node": "heading"}`, or
/// `{"collection": {"name": ..., "shape": ...}}`) and returns it.
pub fn data_item(value: Value) -> Result<Data, String> {
    let data: Data =
        serde_json::from_value(value).map_err(|e| format!("invalid data item: {e}"))?;
    lsdocs_plugin_sdk::hooks::check_data(&data)?;
    Ok(data)
}

/// Reads the formats of a renderer, each its name or a map shaped like
/// [`RenderFormat`] (`{"name": "pdf", "markup": "typst"}`).
pub fn render_formats(value: Value) -> Result<Vec<RenderFormat>, String> {
    let Value::Array(formats) = value else {
        return Err(format!("`formats` is {}, not a list", kind_of(&value)));
    };
    formats
        .into_iter()
        .map(|format| match format {
            Value::String(name) => Ok(RenderFormat::from(name.as_str())),
            format => serde_json::from_value(format).map_err(|e| format!("invalid format: {e}")),
        })
        .collect()
}

/// The format of a request's `params`, which is put into them in full if
/// they have its name alone, or HTML if they have none.
fn params_format(params: &mut Value) -> Result<FormatInfo, String> {
    let format = match params.get("format") {
        None | Some(Value::Null) => FormatInfo::default(),
        Some(Value::String(name)) => RenderFormat::from(name.as_str()).info(),
        Some(format) => {
            serde_json::from_value(format.clone()).map_err(|e| format!("invalid format: {e}"))?
        }
    };
    if let Some(params) = params.as_object_mut() {
        params.insert("format".into(), serde_json::json!(format));
    }
    Ok(format)
}

/// Calls one of `plugin`'s handlers as the host would, with `collections`
/// delivered first (see [`deliver`]), for the bindings' test helpers:
/// `method` is that of the request, and `params` and the result are as on
/// the wire, except that a format may be its name alone.
pub async fn request(
    plugin: &Plugin,
    ctx: &Context,
    setup: &Setup,
    method: &str,
    mut params: Value,
    collections: Value,
) -> Result<Value, String> {
    fn decode<T: DeserializeOwned>(method: &str, params: Value) -> Result<T, String> {
        serde_json::from_value(params).map_err(|e| format!("invalid {method} params: {e}"))
    }
    fn encode<T: Serialize>(result: PluginResult<T>) -> Result<Value, String> {
        serde_json::to_value(result.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
    let format = params_format(&mut params)?;
    deliver(plugin, ctx, &format, collections).await?;
    match method {
        "hook/document" => encode(plugin.hook_document(decode(method, params)?, ctx).await),
        "hook/project" => encode(plugin.hook_project(decode(method, params)?, ctx).await),
        "initialize" => encode(Ok(plugin.initialize_result(setup))),
        "parse" => encode(plugin.parse(decode(method, params)?, ctx).await),
        "render" => encode(plugin.render(decode(method, params)?, ctx).await),
        "draw" => encode(plugin.draw_nodes(decode(method, params)?, ctx).await),
        other => Err(format!("unknown method {other:?}")),
    }
}

/// The names of the collections among `data`.
pub fn collections_read(data: &[Data]) -> Vec<String> {
    lsdocs_plugin_sdk::hooks::collections_read(data)
}

/// Delivers collections of `format` to `plugin` as the host does before a
/// hook runs:
/// `collections` maps each name to its entries, each
/// `{"from", "source"?, "value"}` (`from` defaults to `"test"`).
pub async fn deliver(
    plugin: &Plugin,
    ctx: &Context,
    format: &FormatInfo,
    collections: Value,
) -> Result<(), String> {
    let collections: serde_json::Map<String, Value> = match collections {
        Value::Null => return Ok(()),
        v => serde_json::from_value(v).map_err(|e| format!("invalid collections: {e}"))?,
    };
    for (name, entries) in collections {
        let Value::Array(entries) = entries else {
            return Err(format!("the entries of `{name}` are not a list"));
        };
        let entries = entries
            .into_iter()
            .map(|mut e| {
                if let Some(o) = e.as_object_mut() {
                    o.entry("from").or_insert(Value::String("test".into()));
                }
                serde_json::from_value::<Entry>(e)
                    .map_err(|e| format!("invalid entry in `{name}`: {e}"))
            })
            .collect::<Result<_, _>>()?;
        plugin
            .collection(
                CollectionParams {
                    name,
                    entries,
                    format: format.clone(),
                },
                ctx,
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Runs `plugin`'s hooks over `documents` as the host would (see
/// `lsdocs_plugin_sdk::testing::run`) and returns
/// `{"documents", "diagnostics", "collections"}`: the documents, the
/// diagnostics the hooks reported (document hooks' by document, then
/// project hooks'), and the entries written to each collection, stamped
/// with `from` and `source`.
pub async fn run(plugin: &Plugin, ctx: &Context, documents: Value) -> Result<Value, String> {
    let documents: Vec<Document> =
        serde_json::from_value(documents).map_err(|e| format!("invalid documents: {e}"))?;
    let run = lsdocs_plugin_sdk::testing::run(plugin, ctx, documents)
        .await
        .map_err(|e| e.to_string())?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut docs = Vec::new();
    for (document, d) in &run.documents {
        docs.push(document);
        diagnostics.extend(d.iter().cloned());
    }
    diagnostics.extend(run.project_diagnostics.iter().cloned());
    serde_json::to_value(serde_json::json!({
        "documents": docs,
        "diagnostics": diagnostics,
        "collections": run.collections(),
    }))
    .map_err(|e| e.to_string())
}

/// The entries of the collection `name`, which the running hook (or the
/// renderer) declares in its reads, as values: `{"from", "source"?,
/// "value"}`.
pub fn entries(ctx: &Context, name: &str) -> Result<Value, String> {
    let entries = ctx.entries_value(name).map_err(|e| e.to_string())?;
    serde_json::to_value(&*entries).map_err(|e| e.to_string())
}

/// The format of the request, as a value: `{"name", "markup"}`. Fails in a
/// hook that does not declare that it reads the format.
pub fn format(ctx: &Context) -> Result<Value, String> {
    let format = ctx.format().map_err(|e| e.to_string())?;
    serde_json::to_value(format).map_err(|e| e.to_string())
}

/// For a renderer: the files that what plugins drew on the page names, as
/// values.
pub fn drawn_files(ctx: &Context) -> Result<Value, String> {
    serde_json::to_value(ctx.drawn_files()).map_err(|e| e.to_string())
}

/// Writes `bytes` to `path` in the session's stash and returns the file
/// content naming it, `{"stash": path}`, for a file entry.
pub fn stash_write(ctx: &Context, path: &str, bytes: &[u8]) -> Result<Value, String> {
    let file = ctx.stash().write(path, bytes).map_err(|e| e.to_string())?;
    serde_json::to_value(file).map_err(|e| e.to_string())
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

    fn formats() -> Vec<RenderFormat> {
        render_formats(json!(["txt"])).unwrap()
    }

    fn txt() -> FormatInfo {
        formats()[0].info()
    }

    fn doc() -> Document {
        let mut doc = Document::new("a.txt");
        doc.children.push(text("hi"));
        doc
    }

    #[test]
    fn commands_become_the_plugins() {
        let handler: Arc<dyn CommandHandler> =
            Arc::new(|args: Vec<String>, _: PathBuf, _: &Context| args.len() as i32);
        let plugin = DynamicPlugin {
            name: "dyn".into(),
            version: "1".into(),
            commands: vec![(
                CommandSpec {
                    name: "count".into(),
                    summary: "Count the arguments".into(),
                    each: true,
                },
                handler,
            )],
            ..DynamicPlugin::default()
        }
        .into_plugin();
        let commands = plugin.capabilities().commands;
        assert!(commands.len() == 1 && commands[0].each);
        let setup = lsdocs_plugin_sdk::testing::setup(&plugin, Default::default());
        let ctx = lsdocs_plugin_sdk::testing::context(&setup);
        let params = lsdocs_plugin_sdk::protocol::CommandParams {
            name: "count".into(),
            args: vec!["a".into(), "b".into()],
            cwd: ".".into(),
        };
        assert_eq!(plugin.run_command(params, &ctx).unwrap().exit_code, 2);
    }

    fn sample() -> DynamicPlugin {
        DynamicPlugin {
            name: "dyn".into(),
            version: "1.0.0".into(),
            max_concurrency: Some(1),
            config_files: Vec::new(),
            commands: Vec::new(),
            builtins: Builtins::default(),
            render_reads: Vec::new(),
            render_writes: Vec::new(),
            render_draws: Vec::new(),
            draws: Vec::new(),
            parse: Some((
                vec!["txt".into()],
                // Returns just a document, without `source`.
                handler(|params, _| {
                    Ok(json!({"children": [{"type": "text", "value": params["text"]}]}))
                }),
            )),
            render: Some((
                formats(),
                handler(|params, ctx| {
                    Ok(json!(format!(
                        "{}: {}",
                        ctx.site().title.as_deref().unwrap_or(""),
                        params["document"]["children"][0]["value"].as_str().unwrap()
                    )))
                }),
            )),
            hooks: Vec::new(),
            defines: None,
        }
    }

    fn decl(json: Value) -> HookDecl {
        hook_decl(json).unwrap()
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
        let caps = sample().into_plugin().capabilities();
        assert_eq!(caps.parse.as_ref().unwrap().extensions, ["txt"]);
        assert!(caps.hooks.is_empty());
        assert_eq!(caps.render.unwrap().formats, formats());
        assert_eq!(caps.max_concurrency, Some(1));
    }

    /// A collection item: `name`, with entries shaped `shape`.
    fn collection(name: &str, shape: Value) -> Value {
        json!({"collection": {"name": name, "shape": shape}})
    }

    fn pages() -> Value {
        collection(
            "pages",
            serde_json::to_value(lsdocs_plugin_sdk::protocol::pages_shape()).unwrap(),
        )
    }

    fn files() -> Value {
        collection(
            "files",
            serde_json::to_value(lsdocs_plugin_sdk::protocol::files_shape()).unwrap(),
        )
    }

    /// A project hook in `index` writing files from the `pages`
    /// collection: one with bytes, one in the stash.
    fn files_hook() -> (HookDecl, Handler) {
        (
            hook_decl(json!({"id": "files", "scope": "project", "stage": "index",
                "reads": [pages()], "writes": [files()]}))
            .unwrap(),
            handler(|_, ctx| {
                let pages = entries(&ctx, "pages")?;
                let count = pages.as_array().map_or(0, Vec::len);
                let stashed = stash_write(
                    &ctx,
                    "deep/list.txt",
                    pages[0]["value"]["path"].as_str().unwrap().as_bytes(),
                )?;
                Ok(json!({"entries": {"files": [
                    {"path": "pages.txt", "content": {"bytes": format!("{count} pages").into_bytes()}},
                    {"path": "list.txt", "content": stashed},
                ]}}))
            }),
        )
    }

    #[tokio::test]
    async fn project_hooks_read_pages_and_write_files() {
        use lsdocs_plugin_sdk::protocol::{FileContent, FileEntry, HookProjectParams};
        let stash = std::env::temp_dir().join(format!("lsdocs-dyn-stash-{}", std::process::id()));
        let plugin = DynamicPlugin {
            hooks: vec![files_hook()],
            ..sample()
        }
        .into_plugin();
        let ctx = Context::new(
            Arc::new(Ignore),
            &lsdocs_plugin_sdk::Setup::with_settings(
                InitializeParams {
                    stash: stash.to_string_lossy().into_owned(),
                    ..InitializeParams::default()
                },
                Value::Null,
            ),
        );
        deliver(
            &plugin,
            &ctx,
            &FormatInfo::default(),
            json!({"pages": [{"from": "lsdocs", "value": {"source": "a.txt", "path": "a.html", "metadata": {}}}]}),
        )
        .await
        .unwrap();
        let result = plugin
            .hook_project(
                HookProjectParams {
                    hook: "files".into(),
                    ..HookProjectParams::default()
                },
                &ctx,
            )
            .await
            .unwrap();
        let files: Vec<FileEntry> = result.entries["files"]
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect();
        assert_eq!(files[0].path, "pages.txt");
        assert_eq!(files[0].content, FileContent::Bytes(b"1 pages".to_vec()));
        assert_eq!(files[1].content, FileContent::Stash("deep/list.txt".into()));
        let written = std::fs::read(stash.join("deep/list.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&stash);
        assert_eq!(written, b"a.html");
    }

    #[tokio::test]
    async fn renderers_declare_and_write_collections() {
        let words = collection("words", json!({"record": {"n": "integer"}}));
        let plugin = DynamicPlugin {
            render: Some((
                formats(),
                handler(|_, _| Ok(json!({"output": "x", "entries": {"words": [{"n": 1}]}}))),
            )),
            render_reads: vec![data_item(pages()).unwrap()],
            render_writes: vec![data_item(words).unwrap()],
            ..sample()
        }
        .into_plugin();
        let caps = plugin.capabilities();
        let render = caps.render.unwrap();
        assert_eq!(collections_read(&render.reads), ["pages"]);
        assert_eq!(collections_read(&render.writes), ["words"]);
        let ctx = ctx();
        let rendered = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: txt(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(rendered.entries["words"], [json!({"n": 1})]);

        // Entries for a collection it does not declare are an error.
        let plugin = DynamicPlugin {
            render: Some((
                formats(),
                handler(|_, _| Ok(json!({"output": "x", "entries": {"other": [1]}}))),
            )),
            ..sample()
        }
        .into_plugin();
        let err = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: txt(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(err.message().contains("`other`"), "{err}");
    }

    #[test]
    fn old_stage_names_are_refused() {
        let err = hook_decl(
            json!({"id": "toc", "scope": "document", "stage": "structure",
            "reads": [], "writes": []}),
        )
        .unwrap_err();
        assert!(err.contains("structure"), "{err}");
        assert!(
            hook_decl(json!({"id": "toc", "scope": "document", "stage": "draft",
                "reads": [], "writes": []}))
            .is_ok()
        );
    }

    #[test]
    fn priority_and_removed_fields() {
        let decl = hook_decl(json!({"id": "t", "scope": "document", "stage": "generate",
            "priority": 700, "reads": [], "writes": []}))
        .unwrap();
        assert_eq!(
            (decl.stage, decl.priority),
            (lsdocs_plugin_sdk::protocol::Stage::Generate, 700)
        );
        for key in ["before", "after"] {
            let err = hook_decl(json!({"id": "t", "scope": "document", "stage": "edit",
                "reads": [], "writes": [], key: ["x/y"]}))
            .unwrap_err();
            assert!(err.contains(&format!("`{key}` was removed")), "{err}");
        }
        let err = hook_decl(json!({"id": "t", "scope": "document", "stage": "edit",
            "reads": [{"documents": {}}], "writes": []}))
        .unwrap_err();
        assert!(err.contains("documents is write-only"), "{err}");
    }

    #[test]
    fn declarations_must_give_reads_and_writes() {
        let err = hook_decl(json!({"id": "toc", "scope": "document", "stage": "layout",
            "writes": []}))
        .unwrap_err();
        assert!(err.contains("hook `toc` must declare `reads`"), "{err}");
        let err = hook_decl(json!({"id": "toc", "scope": "document", "stage": "layout",
            "reads": [], "writes": {"node": "text"}}))
        .unwrap_err();
        assert!(err.contains("`writes` is a map, not a list"), "{err}");
        let err = hook_decl(json!({"id": "toc", "scope": "document", "stage": "layout",
            "reads": [{"node": "*"}], "writes": [{"metadata": "Bad Key"}]}))
        .unwrap_err();
        assert!(err.contains("hook `toc`"), "{err}");
        assert!(data_item(json!({"collection": {"name": "bad name", "shape": "any"}})).is_err());
    }

    #[tokio::test]
    async fn files_hook_without_render_does_not_render() {
        let plugin = DynamicPlugin {
            render: None,
            hooks: vec![files_hook()],
            ..sample()
        }
        .into_plugin();
        let caps = plugin.capabilities();
        assert!(caps.render.is_none());
        let ids: Vec<_> = caps.hooks.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["files"]);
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

        let rendered = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: txt(),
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
            render: Some((formats(), handler(|_, _| Err("boom".into())))),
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
                    format: txt(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.message(), "boom");
    }

    fn toc() -> Value {
        collection("toc", json!("integer"))
    }

    fn hooked() -> Plugin {
        DynamicPlugin {
            hooks: vec![
                (
                    decl(json!({"id": "toc", "scope": "document", "stage": "layout",
                        "reads": [{"node": "heading"}], "writes": [{"metadata": "toc"}, toc()]})),
                    handler(|params, _| {
                        assert_eq!(params["hook"], "toc");
                        Ok(json!({"metadata": {"toc": [1]}, "entries": {"toc": [1]},
                            "dependencies": ["a.txt"]}))
                    }),
                ),
                (
                    decl(json!({"id": "bad", "scope": "document", "stage": "layout",
                        "reads": [], "writes": [{"metadata": "x"}]})),
                    handler(|params, _| Ok(params["document"].clone())),
                ),
                (
                    decl(json!({"id": "shout", "scope": "document", "stage": "draft",
                        "reads": [{"node": "text"}], "writes": [{"node": "text"}]})),
                    // The bare document.
                    handler(|_, _| Ok(json!({"children": [{"type": "text", "value": "HI"}]}))),
                ),
                (
                    decl(json!({"id": "all", "scope": "project", "stage": "edit",
                        "reads": [toc()], "writes": [collection("all", json!("any"))]})),
                    handler(|params, ctx| {
                        assert_eq!(params, json!({"hook": "all"}));
                        let toc = entries(&ctx, "toc")?;
                        Ok(json!({"entries": {"all": [toc]}}))
                    }),
                ),
            ],
            defines: Some(Defines {
                nodes: vec![lsdocs_plugin_sdk::protocol::NodeDefinition {
                    name: "custom:x".into(),
                    ..lsdocs_plugin_sdk::protocol::NodeDefinition::default()
                }],
                ..Defines::default()
            }),
            ..sample()
        }
        .into_plugin()
    }

    #[tokio::test]
    async fn hooks_are_declared_and_run_by_what_they_write() {
        use lsdocs_plugin_sdk::protocol::{HookDocumentParams, HookProjectParams};
        let plugin = hooked();
        let caps = plugin.capabilities();
        let ids: Vec<_> = caps.hooks.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["toc", "bad", "shout", "all"]);
        let ctx = ctx();
        let run = |hook: &str| HookDocumentParams {
            hook: hook.into(),
            document: doc(),
            ..HookDocumentParams::default()
        };
        let toc = plugin.hook_document(run("toc"), &ctx).await.unwrap();
        assert!(toc.document.is_none());
        assert_eq!(toc.metadata.unwrap()["toc"], json!([1]));
        assert_eq!(toc.entries["toc"], [json!(1)]);
        assert_eq!(toc.dependencies, ["a.txt"]);

        // An inspect hook cannot return a document, and the error names it.
        let err = plugin.hook_document(run("bad"), &ctx).await.unwrap_err();
        assert!(err.message().contains("`bad`"), "{err}");
        assert!(err.message().contains("cannot return a document"), "{err}");

        // Writing a node kind makes it a rewrite hook; a bare document is fine.
        let mut params = run("shout");
        params.document.sources = vec!["/src/a.py".into()];
        let shout = plugin.hook_document(params, &ctx).await.unwrap();
        let document = shout.document.unwrap();
        assert_eq!(document.children, [text("HI")]);
        // What it leaves out of the document's files is filled in.
        assert_eq!(document.source, "a.txt");
        assert_eq!(document.sources, ["/src/a.py"]);

        // Project hooks read delivered collections.
        deliver(
            &plugin,
            &ctx,
            &FormatInfo::default(),
            json!({"toc": [{"source": "a.txt", "value": 1}]}),
        )
        .await
        .unwrap();
        let all = plugin
            .hook_project(
                HookProjectParams {
                    hook: "all".into(),
                    ..HookProjectParams::default()
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(
            all.entries["all"],
            [json!([{"from": "test", "source": "a.txt", "value": 1}])]
        );
        let setup = plugin.setup(&InitializeParams::default()).unwrap();
        assert_eq!(
            plugin.capabilities_for(&setup).defines.nodes[0].name,
            "custom:x"
        );
    }

    #[tokio::test]
    async fn run_answers_with_documents_diagnostics_and_collections() {
        let shape = json!({"record": {"n": "integer"}});
        let plugin = DynamicPlugin {
            hooks: vec![
                (
                    decl(json!({"id": "count", "scope": "document", "stage": "edit",
                        "reads": [], "writes": [collection("counts", shape.clone())]})),
                    handler(|params, _| {
                        let n = params["document"]["children"].as_array().map_or(0, Vec::len);
                        Ok(json!({"entries": {"counts": [{"n": n}]}}))
                    }),
                ),
                (
                    decl(json!({"id": "sum", "scope": "project", "stage": "edit",
                        "reads": [collection("counts", shape)], "writes": []})),
                    handler(|_, ctx| {
                        let counts = entries(&ctx, "counts")?;
                        let total: u64 = counts
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|e| e["value"]["n"].as_u64().unwrap())
                            .sum();
                        Ok(json!({"diagnostics": [{"severity": "info", "message": total.to_string()}]}))
                    }),
                ),
            ],
            ..sample()
        }
        .into_plugin();
        let mut b = Document::new("b.txt");
        b.children.extend([text("x"), text("y")]);
        let run = run(&plugin, &ctx(), json!([doc(), b])).await.unwrap();
        assert_eq!(run["documents"].as_array().unwrap().len(), 2);
        assert_eq!(run["diagnostics"][0]["message"], "3");
        assert_eq!(
            run["collections"]["counts"][1],
            json!({"from": "dyn", "source": "b.txt", "value": {"n": 2}})
        );
    }

    #[test]
    fn a_request_has_a_format() {
        for (params, name) in [
            (json!({}), "html"),
            (json!({"format": "pdf"}), "pdf"),
            (json!({"format": {"name": "x", "markup": "y"}}), "x"),
        ] {
            let mut params = params;
            assert_eq!(params_format(&mut params).unwrap().name, name);
            assert_eq!(params["format"]["name"], name);
        }
    }

    #[test]
    fn formats_are_names_or_maps() {
        let formats =
            render_formats(json!(["html", {"name": "pdf", "markup": "typst", "pages": false}]))
                .unwrap();
        assert_eq!(formats[0], RenderFormat::from("html"));
        assert_eq!(formats[1].info().markup, "typst");
        assert!(!formats[1].pages);
        assert!(render_formats(json!("html")).is_err());
        assert!(render_formats(json!([{"markup": "typst"}])).is_err());
    }

    /// A plugin that draws `custom:button` with `result`.
    fn drawing(result: fn(Value) -> Value) -> Plugin {
        DynamicPlugin {
            draws: vec![(
                "button".into(),
                vec!["txt".into()],
                handler(move |params, _| Ok(result(params))),
            )],
            ..sample()
        }
        .into_plugin()
    }

    async fn draw(result: fn(Value) -> Value) -> Result<Value, String> {
        let plugin = drawing(result);
        let setup = lsdocs_plugin_sdk::testing::setup(
            &DynamicPlugin::default().into_plugin(),
            InitializeParams::default(),
        );
        let params = json!({"format": "txt", "source": "a.txt", "nodes": [
            {"type": "custom", "kind": "button", "children": [{"type": "text", "value": "Go"}]}]});
        request(&plugin, &ctx(), &setup, "draw", params, Value::Null).await
    }

    #[tokio::test]
    async fn drawings_mix_markup_and_nodes() {
        let result = draw(|params| {
            assert_eq!(params["source"], "a.txt");
            assert_eq!(params["format"], json!({"name": "txt", "markup": "txt"}));
            json!(["[", params["node"]["children"][0], "]"])
        })
        .await
        .unwrap();
        assert_eq!(
            result["drawn"],
            json!([[
                {"type": "raw", "format": "txt", "value": "["},
                {"type": "text", "value": "Go"},
                {"type": "raw", "format": "txt", "value": "]"},
            ]])
        );
        let result = draw(|_| {
            json!({"nodes": ["x"], "dependencies": ["a.svg"],
                "files": [{"path": "a.svg", "content": {"bytes": [1]}}]})
        })
        .await
        .unwrap();
        assert_eq!(result["files"][0]["path"], "a.svg");
        assert_eq!(result["dependencies"], json!(["a.svg"]));
        let result = draw(|_| Value::Null).await.unwrap();
        assert_eq!(result["drawn"], json!([null]));
        let err = draw(|_| json!([{"type": "text"}])).await.unwrap_err();
        assert!(err.contains("invalid node"), "{err}");
    }
}

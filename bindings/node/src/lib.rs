//! Native part of the `@lsdocs/plugin` npm package.
//!
//! The JavaScript API lives in `index.js`; this module provides what it
//! wraps:
//!
//! - `NativePlugin`: a plugin definition holding JS handler functions.
//! - `serve(plugin)`: runs the plugin until the host is done (a Promise).
//! - `call(plugin, method, params, site, settings, config, project)`: runs one handler
//!   in-process with a fake host, for tests (a Promise).
//!
//! Values cross between JS and Rust as JSON strings. `index.js` wraps each
//! user handler as `(input: string) => Promise<string>`, where `input` is
//! `{"params", "project", "site", "settings", "config", "exports"}` (`exports`:
//! the exports a hook declares it reads, by name, as delivered) and the reply is
//! `{"result", "events"}` or `{"error", "events"}`. Events (log lines,
//! progress, diagnostics) recorded during the call are sent to the host once
//! the handler finishes.

use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_plugin_sdk::protocol::{
    Data, Defines, Diagnostic, ExportParams, HookDecl, HookDocumentParams, HookProjectParams,
    InitializeParams, LogLevel, PROTOCOL_VERSION as VERSION, ParseParams, ParseTransformEachParams,
    ProjectInfo, RenderParams, RenderTransformAllParams, RenderTransformEachParams, SiteInfo,
};
use lsdocs_plugin_sdk::{BoxFuture, Context, Event, EventSink, Kind, PluginError};
use lsdocs_plugin_sdk_bindings::{DynamicPlugin, Handler, Value};
use napi::bindgen_prelude::{Function, Promise, PromiseRaw};
use napi::threadsafe_function::ThreadsafeFunction;
use napi::{Env, Error, Result, Status};
use napi_derive::napi;
use serde::Deserialize;

/// Protocol version spoken by this package.
#[napi]
pub const PROTOCOL_VERSION: &str = VERSION;

/// A JS handler, callable from any thread. Weak, so it does not keep the
/// Node.js event loop alive by itself.
type JsHandler = ThreadsafeFunction<String, Promise<String>, String, Status, false, true>;

/// The reply `index.js` sends back from a handler.
#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    events: Vec<JsEvent>,
}

/// An event recorded by the JS context object.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum JsEvent {
    Log {
        level: LogLevel,
        message: String,
    },
    Progress {
        message: String,
        #[serde(default)]
        percentage: Option<u8>,
    },
    Diagnostics {
        diagnostics: Vec<Diagnostic>,
    },
}

/// `exports`: the names of the exports the handler may read (a hook's
/// declared reads). Their values are sent along with each call.
fn js_handler(tsfn: JsHandler, exports: Vec<String>) -> Handler {
    let tsfn = Arc::new(tsfn);
    let exports = Arc::new(exports);
    Arc::new(
        move |params: Value,
              ctx: Context|
              -> BoxFuture<'static, std::result::Result<Value, String>> {
            let tsfn = tsfn.clone();
            let exports = exports.clone();
            Box::pin(async move {
                // What `ctx.export` finds: each declared export's value, or
                // why it cannot be read (not delivered).
                let mut values = serde_json::Map::new();
                let mut unavailable = serde_json::Map::new();
                for name in exports.iter() {
                    match ctx.read_value(name) {
                        Ok(value) => values.insert(name.clone(), (*value).clone()),
                        Err(e) => unavailable.insert(name.clone(), Value::String(e.to_string())),
                    };
                }
                let input = serde_json::json!({
                    "exports": { "values": values, "unavailable": unavailable },
                    "params": params,
                    "project": ctx.project(),
                    "site": ctx.site(),
                    "settings": ctx.settings(),
                    "config": ctx.config(),
                })
                .to_string();
                let promise = tsfn
                    .call_async_catch(input)
                    .await
                    .map_err(|e| e.reason.clone())?;
                let output = promise.await.map_err(|e| e.reason.clone())?;
                let reply: Reply = serde_json::from_str(&output)
                    .map_err(|e| format!("invalid reply from handler: {e}"))?;
                for event in reply.events {
                    match event {
                        JsEvent::Log { level, message } => ctx.log(level, message).await,
                        JsEvent::Progress {
                            message,
                            percentage,
                        } => ctx.progress(message, percentage).await,
                        JsEvent::Diagnostics { diagnostics } => {
                            for d in diagnostics {
                                ctx.diagnostic(d).await;
                            }
                        }
                    }
                }
                match reply.error {
                    Some(error) => Err(error),
                    None => Ok(reply.result),
                }
            })
        },
    )
}

fn build(handler: Function<'_, String, Promise<String>>) -> Result<Handler> {
    build_reading(handler, Vec::new())
}

fn build_reading(
    handler: Function<'_, String, Promise<String>>,
    exports: Vec<String>,
) -> Result<Handler> {
    let tsfn: JsHandler = handler
        .build_threadsafe_function::<String>()
        .weak::<true>()
        .build()?;
    Ok(js_handler(tsfn, exports))
}

fn invalid_arg(message: impl std::fmt::Display) -> Error {
    Error::new(Status::InvalidArg, message.to_string())
}

fn to_napi(message: impl std::fmt::Display) -> Error {
    Error::new(Status::GenericFailure, message.to_string())
}

/// A plugin definition. Use `definePlugin` from the package rather than
/// this class.
#[napi]
pub struct NativePlugin {
    inner: DynamicPlugin,
}

#[napi]
impl NativePlugin {
    /// A plugin with no handlers yet; `max_concurrency` defaults to 1.
    #[napi(constructor)]
    pub fn new(
        name: String,
        version: String,
        max_concurrency: Option<u32>,
        config_files: Option<Vec<String>>,
    ) -> Self {
        Self {
            inner: DynamicPlugin {
                name,
                version,
                max_concurrency: Some(max_concurrency.unwrap_or(1)),
                config_files: config_files.unwrap_or_default(),
                ..DynamicPlugin::default()
            },
        }
    }

    /// Sets the parser for files with these extensions.
    #[napi]
    pub fn set_parse(
        &mut self,
        extensions: Vec<String>,
        handler: Function<'_, String, Promise<String>>,
    ) -> Result<()> {
        self.inner.parse = Some((extensions, build(handler)?));
        Ok(())
    }

    /// Sets the `parse/transform/each` handler.
    #[napi]
    pub fn set_read(&mut self, handler: Function<'_, String, Promise<String>>) -> Result<()> {
        self.inner.read = Some(build(handler)?);
        Ok(())
    }

    /// Sets the transformer for documents containing these node kinds.
    #[napi]
    pub fn set_apply(
        &mut self,
        nodes: Vec<String>,
        handler: Function<'_, String, Promise<String>>,
    ) -> Result<()> {
        self.inner.apply = Some((nodes, build(handler)?));
        Ok(())
    }

    /// Sets the renderer for these output formats.
    #[napi]
    pub fn set_render(
        &mut self,
        formats: Vec<String>,
        handler: Function<'_, String, Promise<String>>,
    ) -> Result<()> {
        self.inner.render = Some((formats, build(handler)?));
        Ok(())
    }

    /// Sets the `render/transform/all` handler, which returns site-wide files.
    #[napi]
    pub fn set_render_all(&mut self, handler: Function<'_, String, Promise<String>>) -> Result<()> {
        self.inner.render_all = Some(build(handler)?);
        Ok(())
    }

    /// Declares a hook: `decl` is a `HookDecl` as JSON. Fails (as an
    /// `InvalidArg` error) on a declaration the SDK rejects.
    #[napi]
    pub fn add_hook(
        &mut self,
        decl: String,
        handler: Function<'_, String, Promise<String>>,
    ) -> Result<()> {
        let decl: HookDecl =
            serde_json::from_str(&decl).map_err(|e| invalid_arg(format!("invalid hook: {e}")))?;
        lsdocs_plugin_sdk::hooks::check_decl(&decl).map_err(invalid_arg)?;
        let exports = decl
            .reads
            .iter()
            .flatten()
            .filter_map(|d| match d {
                Data::Export(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        self.inner
            .hooks
            .push((decl, build_reading(handler, exports)?));
        Ok(())
    }

    /// Sets what the plugin defines: `Defines` as JSON.
    #[napi]
    pub fn set_defines(&mut self, defines: String) -> Result<()> {
        let defines: Defines = serde_json::from_str(&defines)
            .map_err(|e| invalid_arg(format!("invalid definitions: {e}")))?;
        self.inner.defines = Some(defines);
        Ok(())
    }

    /// The capabilities reported to the host, as JSON.
    #[napi]
    pub fn capabilities(&self) -> Result<String> {
        serde_json::to_string(&self.inner.clone().into_plugin().capabilities()).map_err(to_napi)
    }
}

/// Checks the name in a piece of data: `kind` is "node", "metadata" or
/// "export"; fails (as an `InvalidArg` error) if `name` is malformed.
#[napi]
pub fn check_data(kind: String, name: String) -> Result<()> {
    let data = match kind.as_str() {
        "node" => Data::Node(name),
        "metadata" => Data::Metadata(name),
        "export" => Data::Export(name),
        other => return Err(invalid_arg(format!("unknown kind {other:?}"))),
    };
    lsdocs_plugin_sdk::hooks::check_data(&data).map_err(invalid_arg)
}

/// The core node kinds, as the `type` strings of their nodes.
#[napi]
pub fn node_kinds() -> Vec<String> {
    Kind::ALL.iter().map(|k| k.name().to_owned()).collect()
}

/// Serves `plugin` over stdio (or `LSDOCS_PIPE`). Resolves when the host is
/// done with it.
#[napi]
pub fn serve<'env>(env: &'env Env, plugin: &NativePlugin) -> Result<PromiseRaw<'env, ()>> {
    let plugin = plugin.inner.clone().into_plugin();
    env.spawn_future(async move { lsdocs_plugin_sdk::serve(plugin).await.map_err(to_napi) })
}

/// Records events for `call`.
#[derive(Default)]
struct Recorder(Mutex<Vec<Event>>);

impl EventSink for Recorder {
    fn send(&self, event: Event) -> BoxFuture<'_, ()> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
        Box::pin(async {})
    }
}

fn event_value(event: Event) -> serde_json::Result<Value> {
    let (kind, value) = match event {
        Event::Log(p) => ("log", serde_json::to_value(p)),
        Event::Progress(p) => ("progress", serde_json::to_value(p)),
        Event::Diagnostics(p) => ("diagnostics", serde_json::to_value(p)),
    };
    let mut value = value?;
    value["kind"] = Value::String(kind.into());
    Ok(value)
}

fn to_json<T: serde::Serialize>(
    result: std::result::Result<T, PluginError>,
) -> std::result::Result<Value, String> {
    let value = result.map_err(|e| e.to_string())?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn decode<T: serde::de::DeserializeOwned>(
    method: &str,
    value: Value,
) -> std::result::Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("invalid {method} params: {e}"))
}

/// Calls one of the plugin's handlers in-process, as the host would.
/// Arguments are JSON; resolves to JSON `{"result", "events"}`. For tests;
/// see `@lsdocs/plugin/testing`.
// Mirrors the test helper's keyword arguments, one per context field.
#[allow(clippy::too_many_arguments)]
#[napi]
pub fn call<'env>(
    env: &'env Env,
    plugin: &NativePlugin,
    method: String,
    params: String,
    site: Option<String>,
    settings: Option<String>,
    config: Option<String>,
    project: Option<String>,
    exports: Option<String>,
) -> Result<PromiseRaw<'env, String>> {
    let parse = |what: &str, json: Option<String>| -> Result<Value> {
        match json {
            Some(json) => {
                serde_json::from_str(&json).map_err(|e| to_napi(format!("invalid {what}: {e}")))
            }
            None => Ok(Value::Null),
        }
    };
    let params = parse("params", Some(params))?;
    // The values the host delivers before a hook runs, by export name.
    let exports: serde_json::Map<String, Value> = match parse("exports", exports)? {
        Value::Null => Default::default(),
        v => serde_json::from_value(v).map_err(|e| to_napi(format!("invalid exports: {e}")))?,
    };
    let site: SiteInfo = match parse("site", site)? {
        Value::Null => SiteInfo::default(),
        v => serde_json::from_value(v).map_err(|e| to_napi(format!("invalid site: {e}")))?,
    };
    let project: ProjectInfo = match parse("project", project)? {
        Value::Null => ProjectInfo::default(),
        v => serde_json::from_value(v).map_err(|e| to_napi(format!("invalid project: {e}")))?,
    };
    let config: lsdocs_plugin_sdk::protocol::ConfigInfo = match parse("config", config)? {
        Value::Null => Default::default(),
        v => serde_json::from_value(v).map_err(|e| to_napi(format!("invalid config: {e}")))?,
    };
    let init = InitializeParams {
        protocol_version: VERSION.into(),
        project,
        site,
        config,
        ..InitializeParams::default()
    };
    let plugin = plugin.inner.clone().into_plugin();
    // Settings given are used as they are; otherwise the plugin reads its
    // `config_files`, as it would at `initialize`.
    let setup = match settings {
        Some(json) => lsdocs_plugin_sdk::Setup::with_settings(init, parse("settings", Some(json))?),
        None => plugin.setup(&init).map_err(to_napi)?,
    };
    env.spawn_future(async move {
        let recorder = Arc::new(Recorder::default());
        let ctx = Context::new(recorder.clone(), &setup);
        // Deliver the exports first, as the host does before a hook.
        for (name, value) in exports {
            plugin
                .export(ExportParams { name, value }, &ctx)
                .await
                .map_err(to_napi)?;
        }
        let result = match method.as_str() {
            "hook/document" => match decode::<HookDocumentParams>("hook/document", params) {
                Ok(p) => to_json(plugin.hook_document(p, &ctx).await),
                Err(e) => Err(e),
            },
            "hook/project" => match decode::<HookProjectParams>("hook/project", params) {
                Ok(p) => to_json(plugin.hook_project(p, &ctx).await),
                Err(e) => Err(e),
            },
            "initialize" => to_json(Ok(plugin.initialize_result(&setup))),
            "parse" => match decode::<ParseParams>("parse", params) {
                Ok(p) => to_json(plugin.parse(p, &ctx).await),
                Err(e) => Err(e),
            },
            "parse/transform/each" => {
                match decode::<ParseTransformEachParams>("parse/transform/each", params) {
                    Ok(p) => to_json(plugin.read(p, &ctx).await),
                    Err(e) => Err(e),
                }
            }
            "render/transform/each" => {
                match decode::<RenderTransformEachParams>("render/transform/each", params) {
                    Ok(p) => to_json(plugin.apply(p, &ctx).await),
                    Err(e) => Err(e),
                }
            }
            "render" => match decode::<RenderParams>("render", params) {
                Ok(p) => to_json(plugin.render(p, &ctx).await),
                Err(e) => Err(e),
            },
            "render/transform/all" => {
                match decode::<RenderTransformAllParams>("render/transform/all", params) {
                    Ok(p) => to_json(plugin.render_all(p, &ctx).await),
                    Err(e) => Err(e),
                }
            }
            other => Err(format!("unknown method {other:?}")),
        }
        .map_err(to_napi)?;
        let events: Vec<Value> =
            std::mem::take(&mut *recorder.0.lock().unwrap_or_else(PoisonError::into_inner))
                .into_iter()
                .map(event_value)
                .collect::<serde_json::Result<_>>()
                .map_err(to_napi)?;
        Ok(serde_json::json!({ "result": result, "events": events }).to_string())
    })
}

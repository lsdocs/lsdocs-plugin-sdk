//! Native part of the `@lsdocs/plugin` npm package.
//!
//! The JavaScript API lives in `index.js`; this module provides what it
//! wraps:
//!
//! - `NativePlugin`: a plugin definition holding JS handler functions.
//! - `serve(plugin)`: runs the plugin until the host is done (a Promise);
//!   `main(plugin, args)`: the program's command line (a Promise of the
//!   exit code; see the SDK's `main`).
//! - `commandOverPipe(...)`: runs one command as the host does, for tests.
//! - `call(plugin, method, params, ...)`: runs one handler in-process with
//!   a fake host, for tests (a Promise); `run(plugin, documents, ...)` runs
//!   every hook.
//! - `stashWrite` / `stashRead`: the stash, for the JS context.
//!
//! Values cross between JS and Rust as JSON strings. `index.js` wraps each
//! user handler as `(input: string) => Promise<string>`, where `input` is
//! `{"params", "project", "site", "settings", "config", "collections",
//! "unread", "stash"}` (`collections`: the entries of the collections the
//! handler declares it reads, by name; `unread`: the collections it writes
//! that nobody reads; `stash`: the stash directory) and the reply is
//! `{"result", "events"}` or `{"error", "events"}`. Events (log lines,
//! progress, diagnostics) recorded during the call are sent to the host once
//! the handler finishes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_plugin_sdk::protocol::{
    Builtins, CommandParams, CommandSpec, Data, Defines, Diagnostic, FileContent,
    HookDocumentParams, HookProjectParams, InitializeParams, LogLevel, PROTOCOL_VERSION as VERSION,
    ParseParams, ProjectInfo, RenderParams, SiteInfo,
};
use lsdocs_plugin_sdk::{
    BoxFuture, CommandHandler, Context, Event, EventSink, Kind, Plugin, PluginError, Setup,
};
use lsdocs_plugin_sdk_bindings::{DynamicPlugin, Handler, Value, collections_read};
use napi::bindgen_prelude::{Buffer, Function, Promise, PromiseRaw};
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

/// The collection names a handler reads and writes (from its declaration).
#[derive(Default)]
struct Declared {
    reads: Vec<String>,
    writes: Vec<String>,
}

/// `declared`: the collections the handler reads, whose entries are sent
/// along with each call, and those it writes, for `ctx.isUnread`.
fn js_handler(tsfn: JsHandler, declared: Declared) -> Handler {
    let tsfn = Arc::new(tsfn);
    let declared = Arc::new(declared);
    Arc::new(
        move |params: Value,
              ctx: Context|
              -> BoxFuture<'static, std::result::Result<Value, String>> {
            let tsfn = tsfn.clone();
            let declared = declared.clone();
            Box::pin(async move {
                // What `ctx.entries` finds: each declared collection's
                // entries, or why it cannot be read (not delivered).
                let mut values = serde_json::Map::new();
                let mut unavailable = serde_json::Map::new();
                for name in &declared.reads {
                    match lsdocs_plugin_sdk_bindings::entries(&ctx, name) {
                        Ok(value) => values.insert(name.clone(), value),
                        Err(e) => unavailable.insert(name.clone(), Value::String(e)),
                    };
                }
                let unread: Vec<&String> = declared
                    .writes
                    .iter()
                    .filter(|n| ctx.is_unread_name(n))
                    .collect();
                let input = serde_json::json!({
                    "collections": { "values": values, "unavailable": unavailable },
                    "unread": unread,
                    "stash": ctx.stash().dir(),
                    "params": params,
                    "project": ctx.project(),
                    "site": &*ctx.site(),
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

fn build(handler: Function<'_, String, Promise<String>>, declared: Declared) -> Result<Handler> {
    let tsfn: JsHandler = handler
        .build_threadsafe_function::<String>()
        .weak::<true>()
        .build()?;
    Ok(js_handler(tsfn, declared))
}

/// A command whose handler is a wrapped JS function: its params are
/// `{"args", "cwd"}` and its result the exit code. The handler runs on
/// the JS thread; this waits for it on the worker thread the SDK runs
/// commands on.
struct JsCommand(Handler);

impl CommandHandler for JsCommand {
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32 {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!("/plugin: a command ran outside a runtime");
            return 1;
        };
        let params = serde_json::json!({ "args": args, "cwd": cwd.to_string_lossy() });
        match handle.block_on((self.0)(params, ctx.clone())) {
            Ok(Value::Null) => 0,
            Ok(Value::Number(n)) => n.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(1),
            Ok(other) => {
                eprintln!("/plugin: a command returned {other}, not an exit code");
                1
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        }
    }
}

/// A JSON list of data items, checked.
fn data_list(what: &str, json: Option<String>) -> Result<Vec<Data>> {
    let Some(json) = json else {
        return Ok(Vec::new());
    };
    let items: Vec<Value> =
        serde_json::from_str(&json).map_err(|e| invalid_arg(format!("invalid {what}: {e}")))?;
    items
        .into_iter()
        .map(|v| lsdocs_plugin_sdk_bindings::data_item(v).map_err(invalid_arg))
        .collect()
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

    /// Sets the parser for files with these extensions; `builtins` is a
    /// `Builtins` as JSON (the directives and roles the format builds in).
    #[napi]
    pub fn set_parse(
        &mut self,
        extensions: Vec<String>,
        handler: Function<'_, String, Promise<String>>,
        builtins: Option<String>,
    ) -> Result<()> {
        if let Some(json) = builtins {
            self.inner.builtins = serde_json::from_str::<Builtins>(&json)
                .map_err(|e| invalid_arg(format!("invalid builtins: {e}")))?;
        }
        self.inner.parse = Some((extensions, build(handler, Declared::default())?));
        Ok(())
    }

    /// Sets the renderer for these output formats; `reads` and `writes`
    /// are JSON lists of the collection items it reads and writes.
    #[napi]
    pub fn set_render(
        &mut self,
        formats: Vec<String>,
        handler: Function<'_, String, Promise<String>>,
        reads: Option<String>,
        writes: Option<String>,
    ) -> Result<()> {
        let (reads, writes) = (data_list("reads", reads)?, data_list("writes", writes)?);
        lsdocs_plugin_sdk::hooks::check_render(&reads, &writes).map_err(invalid_arg)?;
        let declared = Declared {
            reads: collections_read(&reads),
            writes: collections_read(&writes),
        };
        self.inner.render_reads = reads;
        self.inner.render_writes = writes;
        self.inner.render = Some((formats, build(handler, declared)?));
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
        let decl: Value =
            serde_json::from_str(&decl).map_err(|e| invalid_arg(format!("invalid hook: {e}")))?;
        let decl = lsdocs_plugin_sdk_bindings::hook_decl(decl).map_err(invalid_arg)?;
        let declared = Declared {
            reads: collections_read(&decl.reads),
            writes: collections_read(&decl.writes),
        };
        self.inner.hooks.push((decl, build(handler, declared)?));
        Ok(())
    }

    /// Adds a command; the handler's result is the exit code. Fails (as an
    /// `InvalidArg` error) on an invalid or repeated name.
    #[napi]
    pub fn add_command(
        &mut self,
        name: String,
        summary: String,
        handler: Function<'_, String, Promise<String>>,
    ) -> Result<()> {
        if !lsdocs_plugin_sdk::protocol::valid_command_name(&name) {
            return Err(invalid_arg(format!(
                "the command name `{name}` is not valid (lowercase letters, digits and `-`, \
                 starting with a letter)"
            )));
        }
        if self.inner.commands.iter().any(|(c, _)| c.name == name) {
            return Err(invalid_arg(format!("two commands are named `{name}`")));
        }
        let handler = build(handler, Declared::default())?;
        self.inner
            .commands
            .push((CommandSpec { name, summary }, Arc::new(JsCommand(handler))));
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

/// Checks a data item in wire form, as JSON (e.g. `{"node": "heading"}`);
/// fails (as an `InvalidArg` error) if it is malformed.
#[napi]
pub fn check_data(item: String) -> Result<()> {
    let item: Value = serde_json::from_str(&item).map_err(invalid_arg)?;
    lsdocs_plugin_sdk_bindings::data_item(item)
        .map(|_| ())
        .map_err(invalid_arg)
}

/// The shapes of the host's collections, as JSON: `{"pages", "files"}`.
#[napi]
pub fn host_shapes() -> Result<String> {
    serde_json::to_string(&serde_json::json!({
        "pages": lsdocs_plugin_sdk::protocol::pages_shape(),
        "files": lsdocs_plugin_sdk::protocol::files_shape(),
    }))
    .map_err(to_napi)
}

/// Writes `data` to `path` in the stash directory `dir` (`path` relative,
/// `/`-separated, inside it) and returns the file content naming it, as
/// JSON: `{"stash": path}`.
#[napi]
pub fn stash_write(dir: String, path: String, data: Buffer) -> Result<String> {
    let file = lsdocs_plugin_sdk::Stash::new(dir)
        .write(&path, &data)
        .map_err(to_napi)?;
    serde_json::to_string(&file).map_err(to_napi)
}

/// The bytes of a file entry's content (`{"stash": path}` or `{"bytes":
/// [...]}`, as JSON), a relative stash path read from `dir`.
#[napi]
pub fn stash_read(dir: Option<String>, file: String) -> Result<Buffer> {
    let content: FileContent = serde_json::from_str(&file)
        .map_err(|e| invalid_arg(format!("invalid file content: {e}")))?;
    let stash = match dir {
        Some(dir) => lsdocs_plugin_sdk::Stash::new(dir),
        None => lsdocs_plugin_sdk::Stash::default(),
    };
    let bytes = stash
        .read(&lsdocs_plugin_sdk::shape::File(content))
        .map_err(to_napi)?;
    Ok(bytes.into())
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

/// The program's command line over `args` (without the program's name):
/// resolves to the exit code. Runs on a worker thread, so command handlers
/// (on the JS thread) can run meanwhile.
#[napi]
pub fn main<'env>(
    env: &'env Env,
    plugin: &NativePlugin,
    args: Vec<String>,
) -> Result<PromiseRaw<'env, i32>> {
    let plugin = plugin.inner.clone().into_plugin();
    let args = args.into_iter().map(Into::into).collect();
    env.spawn_future(async move {
        tokio::task::spawn_blocking(move || lsdocs_plugin_sdk::main_code(plugin, args))
            .await
            .map_err(to_napi)
    })
}

/// What `commandOverPipe` resolves to.
#[napi(object)]
pub struct CommandRun {
    /// The exit code the `command` request returned.
    pub exit_code: i32,
    /// The program's exit status (null if a signal ended it).
    pub status: Option<i32>,
    /// What the program wrote to stdout.
    pub stdout: Buffer,
    /// What the program wrote to stderr.
    pub stderr: Buffer,
}

/// Starts `argv` with `LSDOCS_PIPE` set and runs the command `name` with
/// `args` in `cwd` over the pipe, as the host does, for tests.
#[napi]
pub fn command_over_pipe<'env>(
    env: &'env Env,
    argv: Vec<String>,
    name: String,
    args: Vec<String>,
    cwd: String,
) -> Result<PromiseRaw<'env, CommandRun>> {
    let (program, rest) = argv
        .split_first()
        .ok_or_else(|| invalid_arg("argv is empty"))?;
    let mut command = std::process::Command::new(program);
    command.args(rest);
    let params = CommandParams { name, args, cwd };
    env.spawn_future(async move {
        let run = tokio::task::spawn_blocking(move || {
            lsdocs_plugin_sdk::testing::command_over_pipe(command, params)
        })
        .await
        .map_err(to_napi)?
        .map_err(to_napi)?;
        Ok(CommandRun {
            exit_code: run.exit_code,
            status: run.output.status.code(),
            stdout: run.output.stdout.into(),
            stderr: run.output.stderr.into(),
        })
    })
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

fn parse_json(what: &str, json: Option<String>) -> Result<Value> {
    match json {
        Some(json) => {
            serde_json::from_str(&json).map_err(|e| to_napi(format!("invalid {what}: {e}")))
        }
        None => Ok(Value::Null),
    }
}

fn decode_or_default<T: serde::de::DeserializeOwned + Default>(
    what: &str,
    json: Option<String>,
) -> Result<T> {
    match parse_json(what, json)? {
        Value::Null => Ok(T::default()),
        v => serde_json::from_value(v).map_err(|e| to_napi(format!("invalid {what}: {e}"))),
    }
}

/// The plugin and its session, as `initialize` would set them up, for
/// `call` and `run`. Settings given are used as they are; otherwise the
/// plugin reads its `config_files`, as it would at `initialize`.
fn session(
    plugin: &NativePlugin,
    site: Option<String>,
    settings: Option<String>,
    config: Option<String>,
    project: Option<String>,
    stash: Option<String>,
) -> Result<(Plugin, Setup)> {
    let init = InitializeParams {
        protocol_version: VERSION.into(),
        project: decode_or_default::<ProjectInfo>("project", project)?,
        site: decode_or_default::<SiteInfo>("site", site)?,
        config: decode_or_default("config", config)?,
        stash: stash.unwrap_or_default(),
        ..InitializeParams::default()
    };
    let plugin = plugin.inner.clone().into_plugin();
    let setup = match settings {
        Some(json) => Setup::with_settings(init, parse_json("settings", Some(json))?),
        None => plugin.setup(&init).map_err(to_napi)?,
    };
    Ok((plugin, setup))
}

fn take_events(recorder: &Recorder) -> Result<Vec<Value>> {
    std::mem::take(&mut *recorder.0.lock().unwrap_or_else(PoisonError::into_inner))
        .into_iter()
        .map(event_value)
        .collect::<serde_json::Result<_>>()
        .map_err(to_napi)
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
    collections: Option<String>,
    stash: Option<String>,
) -> Result<PromiseRaw<'env, String>> {
    let params = parse_json("params", Some(params))?;
    // The entries the host delivers before the call, by collection name.
    let collections = parse_json("collections", collections)?;
    let (plugin, setup) = session(plugin, site, settings, config, project, stash)?;
    env.spawn_future(async move {
        let recorder = Arc::new(Recorder::default());
        let ctx = Context::new(recorder.clone(), &setup);
        lsdocs_plugin_sdk_bindings::deliver(&plugin, &ctx, collections)
            .await
            .map_err(to_napi)?;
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
            "render" => match decode::<RenderParams>("render", params) {
                Ok(p) => to_json(plugin.render(p, &ctx).await),
                Err(e) => Err(e),
            },
            other => Err(format!("unknown method {other:?}")),
        }
        .map_err(to_napi)?;
        let events = take_events(&recorder)?;
        Ok(serde_json::json!({ "result": result, "events": events }).to_string())
    })
}

/// Runs every hook of the plugin over `documents` (JSON) in-process, as
/// the host would. Resolves to JSON `{"result", "events"}`, `result` being
/// `{"documents", "diagnostics", "collections"}`. For tests; see
/// `@lsdocs/plugin/testing`.
#[allow(clippy::too_many_arguments)]
#[napi]
pub fn run<'env>(
    env: &'env Env,
    plugin: &NativePlugin,
    documents: String,
    site: Option<String>,
    settings: Option<String>,
    config: Option<String>,
    project: Option<String>,
    stash: Option<String>,
) -> Result<PromiseRaw<'env, String>> {
    let documents = parse_json("documents", Some(documents))?;
    let (plugin, setup) = session(plugin, site, settings, config, project, stash)?;
    env.spawn_future(async move {
        let recorder = Arc::new(Recorder::default());
        let ctx = Context::new(recorder.clone(), &setup);
        let result = lsdocs_plugin_sdk_bindings::run(&plugin, &ctx, documents)
            .await
            .map_err(to_napi)?;
        let events = take_events(&recorder)?;
        Ok(serde_json::json!({ "result": result, "events": events }).to_string())
    })
}

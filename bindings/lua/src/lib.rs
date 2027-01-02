//! Lua bindings for the lsdocs plugin SDK: the `lsdocs_plugin` Lua module.
//!
//! ```lua
//! local lsdocs = require("lsdocs_plugin")
//! local plugin = lsdocs.plugin("shout", "0.1.0")
//!
//! plugin:hook({
//!   id = "shout",
//!   scope = lsdocs.Scope.DOCUMENT,
//!   stage = lsdocs.Stage.LAYOUT,
//!   reads = { lsdocs.Node.TEXT },
//!   writes = { lsdocs.Node.TEXT },
//! }, function(params, ctx)
//!   local doc = params.document
//!   for _, node in ipairs(doc.children) do
//!     if node.type == "text" then node.value = node.value:upper() end
//!   end
//!   return doc -- shorthand for { document = doc }
//! end)
//!
//! plugin:serve() -- or os.exit(plugin:main()): the program's command line
//! ```
//!
//! A plugin is a [`DynamicPlugin`] whose handlers are Lua functions; the
//! protocol (framing, handshake, cancellation, shutdown) stays in Rust.
//!
//! Values cross as plain Lua tables. Into Lua, JSON `null` is `nil`. Out of
//! Lua, see [`to_json`]: an empty table is an empty list (except as
//! `metadata`), `lsdocs_plugin.object(t)` marks a table as a map, and
//! `lsdocs_plugin.null` is `null`.
//!
//! Threads: handlers must be `Send + Sync`, and Lua values are neither
//! (mlua's `send` feature does not build in module mode). So a handler
//! holds only the registry key of its Lua function, and finds the Lua state
//! through a thread-local that `serve()` and `call()` set: they run the
//! protocol on a single-threaded runtime on their own thread, where every
//! handler then runs, one at a time. The events a handler sends
//! (`ctx:log`, ...) are queued and sent once it returns. The SDK runs a
//! served command on a worker thread, so a command's handler is handed
//! back to the runtime on the Lua state's thread (see [`LuaCommand`]).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_plugin_sdk::protocol::{
    Builtins, CommandSpec, ConfigInfo, Data, Defines, Diagnostic, DiagnosticsParams, FileContent,
    InitializeParams, LogLevel, LogParams, PROTOCOL_VERSION, ProgressParams, ProjectInfo, SiteInfo,
};
use lsdocs_plugin_sdk::{
    BoxFuture, CommandHandler, Context, Event, EventSink, Kind, Plugin, Priority, Setup,
};
use lsdocs_plugin_sdk_bindings::{DynamicPlugin, Handler, Value as Json};
use mlua::{
    Error, Function, Lua, LuaSerdeExt, MultiValue, Result, Table, UserData, UserDataFields,
    UserDataMethods, Value, WeakLua, serde::SerializeOptions,
};

/// The `__name` of the metatable `lsdocs_plugin.object` sets.
const OBJECT: &str = "lsdocs_plugin.object";

/// Tables nested deeper than this are taken for a cycle.
const MAX_DEPTH: usize = 512;

/// Into Lua: `nil` for `null`, and arrays without the array metatable, so
/// values are plain tables.
fn to_lua(lua: &Lua, value: &Json) -> Result<Value> {
    let options = SerializeOptions::new()
        .serialize_none_to_null(false)
        .serialize_unit_to_null(false)
        .set_array_metatable(false);
    lua.to_value_with(value, options)
}

fn is_null(value: &Value) -> bool {
    matches!(value, Value::LightUserData(p) if p.0.is_null())
}

/// Out of Lua, as JSON:
///
/// - `nil` and `lsdocs_plugin.null` are `null`.
/// - A number with no fraction is an integer (LuaJIT has no integers;
///   protocol fields such as a heading's `level` must be integers).
/// - A string is a string if it is UTF-8, else a list of its bytes (how
///   binary `output` reads from JSON).
/// - A table with keys `1..n` is a list; an empty table is an empty list,
///   except as the value of `metadata` (a map in the document tree) or
///   when marked with `lsdocs_plugin.object`; other tables are maps with
///   string keys.
///
/// # Errors
///
/// On values JSON cannot hold: functions, userdata, NaN, keys that are
/// not strings, or tables nested too deep (a cycle).
pub fn to_json(value: &Value) -> Result<Json> {
    to_json_at(value, None, 0)
}

fn to_json_at(value: &Value, key: Option<&str>, depth: usize) -> Result<Json> {
    if depth > MAX_DEPTH {
        return Err(Error::runtime("tables nested too deep (a cycle?)"));
    }
    Ok(match value {
        Value::Nil => Json::Null,
        v if is_null(v) => Json::Null,
        Value::Boolean(b) => Json::Bool(*b),
        Value::Integer(n) => Json::from(*n),
        Value::Number(f) => number(*f)?,
        Value::String(s) => match s.to_str() {
            Ok(s) => Json::String(s.to_owned()),
            Err(_) => Json::Array(s.as_bytes().iter().map(|&b| Json::from(b)).collect()),
        },
        Value::Table(t) => table(t, key, depth)?,
        other => {
            return Err(Error::runtime(format!(
                "cannot send a {} to lsdocs",
                other.type_name()
            )));
        }
    })
}

fn number(f: f64) -> Result<Json> {
    // 2^53: every integer up to it is exact in an f64.
    const EXACT: f64 = 9_007_199_254_740_992.0;
    if f.fract() == 0.0 && f.abs() <= EXACT {
        #[allow(clippy::cast_possible_truncation)]
        return Ok(Json::from(f as i64));
    }
    serde_json::Number::from_f64(f)
        .map(Json::Number)
        .ok_or_else(|| Error::runtime("NaN and infinity cannot be sent to lsdocs"))
}

fn is_object(t: &Table) -> bool {
    t.metatable()
        .and_then(|m| m.raw_get::<Option<String>>("__name").ok().flatten())
        .is_some_and(|name| name == OBJECT)
}

fn table(t: &Table, key: Option<&str>, depth: usize) -> Result<Json> {
    let pairs: Vec<(Value, Value)> = t.pairs::<Value, Value>().collect::<Result<_>>()?;
    let object = is_object(t);
    if pairs.is_empty() {
        return Ok(if object || key == Some("metadata") {
            Json::Object(serde_json::Map::new())
        } else {
            Json::Array(Vec::new())
        });
    }
    let len = t.raw_len();
    if !object && len == pairs.len() {
        let mut items = Vec::with_capacity(len);
        for i in 1..=len {
            let item: Value = t.raw_get(i)?;
            items.push(to_json_at(&item, None, depth + 1)?);
        }
        return Ok(Json::Array(items));
    }
    let mut map = serde_json::Map::new();
    for (k, v) in pairs {
        let Value::String(k) = k else {
            return Err(Error::runtime(format!(
                "a table sent to lsdocs has a {} key; keys must be strings, \
                 or the table a list (keys 1..n)",
                k.type_name()
            )));
        };
        let k = k.to_str()?.to_owned();
        let v = to_json_at(&v, Some(&k), depth + 1)?;
        map.insert(k, v);
    }
    Ok(Json::Object(map))
}

thread_local! {
    /// The Lua state handlers on this thread run in, while `serve()` or
    /// `call()` runs on it.
    static STATE: RefCell<Option<WeakLua>> = const { RefCell::new(None) };
}

/// Runs `f` with `lua` as the state of this thread's handlers.
fn with_state<T>(lua: &Lua, f: impl FnOnce() -> T) -> T {
    let previous = STATE.with(|s| s.replace(Some(lua.weak())));
    let out = f();
    STATE.with(|s| *s.borrow_mut() = previous);
    out
}

fn current_state() -> std::result::Result<Lua, String> {
    STATE
        .with(|s| s.borrow().as_ref().and_then(WeakLua::try_upgrade))
        .ok_or_else(|| {
            "no Lua state on this thread: handlers run from serve() or call()".to_owned()
        })
}

/// Wraps a Lua function `(params, ctx) -> result` as a handler (see the
/// module docs on threads).
fn lua_handler(lua: &Lua, func: Function) -> Result<Handler> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let key = format!(
        "lsdocs_plugin.handler.{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    lua.set_named_registry_value(&key, func)?;
    let key = Arc::new(key);
    Ok(Arc::new(
        move |value: Json, ctx: Context| -> BoxFuture<'static, std::result::Result<Json, String>> {
            let key = key.clone();
            Box::pin(async move {
                let events: Events = Arc::default();
                let result = current_state().and_then(|lua| {
                    let run = || -> Result<Json> {
                        let func: Function = lua.named_registry_value(&key)?;
                        let params = to_lua(&lua, &value)?;
                        let cx = LuaContext {
                            ctx: ctx.clone(),
                            events: events.clone(),
                        };
                        let result: Value = func.call((params, cx))?;
                        to_json(&result)
                    };
                    run().map_err(|e| e.to_string())
                });
                let queued =
                    std::mem::take(&mut *events.lock().unwrap_or_else(PoisonError::into_inner));
                for event in queued {
                    send(&ctx, event).await;
                }
                result
            })
        },
    ))
}

/// A command whose handler is a Lua function, wrapped as a [`Handler`]
/// taking `{ args, cwd }` and returning the exit code. Standalone, the
/// command runs on the Lua state's thread and calls it directly; served,
/// the SDK runs it on a worker thread, so it is spawned onto the runtime
/// (single-threaded, on the Lua state's thread) and waited for.
struct LuaCommand(Handler);

impl CommandHandler for LuaCommand {
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32 {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!("lsdocs_plugin: a command ran outside a runtime");
            return 1;
        };
        let params = serde_json::json!({ "args": args, "cwd": cwd.to_string_lossy() });
        let call = (self.0)(params, ctx.clone());
        let result = if current_state().is_ok() {
            handle.block_on(call)
        } else {
            handle
                .block_on(handle.spawn(call))
                .unwrap_or_else(|e| Err(format!("the command failed: {e}")))
        };
        match result {
            Ok(Json::Null) => 0,
            Ok(Json::Number(n)) => n.as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(1),
            Ok(other) => {
                eprintln!("lsdocs_plugin: a command returned {other}, not an exit code");
                1
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        }
    }
}

/// Events a handler sent, to send once it returns.
type Events = Arc<Mutex<Vec<Event>>>;

async fn send(ctx: &Context, event: Event) {
    match event {
        Event::Log(p) => ctx.log(p.level, p.message).await,
        Event::Progress(p) => ctx.progress(p.message, p.percentage).await,
        Event::Diagnostics(d) => {
            for diagnostic in d.diagnostics {
                ctx.diagnostic(diagnostic).await;
            }
        }
    }
}

/// A plugin definition, made by `lsdocs_plugin.plugin(name, version,
/// options)`.
struct LuaPlugin {
    inner: DynamicPlugin,
}

impl UserData for LuaPlugin {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("name", |_, this| Ok(this.inner.name.clone()));
        fields.add_field_method_get("version", |_, this| Ok(this.inner.version.clone()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // `plugin:parse(extensions, f, { directives =, roles = })`: the
        // parser, with the directives and roles the format builds in.
        methods.add_method_mut(
            "parse",
            |lua, this, (extensions, func, options): (Vec<String>, Function, Option<Table>)| {
                if let Some(options) = options {
                    this.inner.builtins =
                        serde_json::from_value::<Builtins>(to_json(&Value::Table(options))?)
                            .map_err(|e| Error::runtime(format!("invalid builtins: {e}")))?;
                }
                this.inner.parse = Some((extensions, lua_handler(lua, func)?));
                Ok(())
            },
        );
        // `plugin:render(formats, f, { reads =, writes =, draws = })`: the
        // renderer, with the collections it reads and writes, and the kinds
        // it draws itself. A format is its name, or `{ name =, markup =,
        // separate =, pages = }`.
        methods.add_method_mut(
            "render",
            |lua, this, (formats, func, options): (Value, Function, Option<Table>)| {
                let formats = lsdocs_plugin_sdk_bindings::render_formats(to_json(&formats)?)
                    .map_err(Error::runtime)?;
                let list = |what: &str| -> Result<Vec<Data>> {
                    let Some(options) = &options else {
                        return Ok(Vec::new());
                    };
                    let items: Value = options.get(what)?;
                    if items.is_nil() {
                        return Ok(Vec::new());
                    }
                    check_items(what, &items)?;
                    match to_json(&items)? {
                        Json::Array(items) => items
                            .into_iter()
                            .map(|i| {
                                lsdocs_plugin_sdk_bindings::data_item(i).map_err(Error::runtime)
                            })
                            .collect(),
                        _ => Ok(Vec::new()),
                    }
                };
                let (reads, writes) = (list("reads")?, list("writes")?);
                lsdocs_plugin_sdk::hooks::check_render(&reads, &writes).map_err(Error::runtime)?;
                this.inner.render_reads = reads;
                this.inner.render_writes = writes;
                this.inner.render_draws = field(options.as_ref(), "draws")?.unwrap_or_default();
                this.inner.render = Some((formats, lua_handler(lua, func)?));
                Ok(())
            },
        );
        // `plugin:draw(kind, markups, f)`: how `custom:<kind>`, which the
        // plugin defines, looks in these markups. `f` gets `{ node =,
        // format =, source = }` and returns what stands for the node: a
        // list of strings in that markup and of nodes; nil if it does not
        // draw this one; or `{ nodes =, files =, diagnostics =,
        // dependencies = }`.
        methods.add_method_mut(
            "draw",
            |lua, this, (kind, markups, func): (String, Vec<String>, Function)| {
                this.inner
                    .draws
                    .push((kind, markups, lua_handler(lua, func)?));
                Ok(())
            },
        );
        // `plugin:hook({ id =, scope =, stage =, priority =, reads =, writes =,
        // formats = }, f)`: declares a hook; `reads` and `writes` are required
        // (`{}` for nothing).
        methods.add_method_mut("hook", |lua, this, (decl, func): (Table, Function)| {
            for what in ["reads", "writes"] {
                let items: Value = decl.get(what)?;
                if !items.is_nil() {
                    check_items(what, &items)?;
                }
            }
            let mut value = to_json(&Value::Table(decl))?;
            // An empty Lua table converts to an empty list already; make
            // sure `{}` given as `reads`/`writes` stays one.
            for what in ["reads", "writes"] {
                if let Some(v) = value.get_mut(what)
                    && v.as_object().is_some_and(serde_json::Map::is_empty)
                {
                    *v = Json::Array(Vec::new());
                }
            }
            let decl = lsdocs_plugin_sdk_bindings::hook_decl(value).map_err(Error::runtime)?;
            this.inner.hooks.push((decl, lua_handler(lua, func)?));
            Ok(())
        });
        // `plugin:defines({ nodes =, directives =, roles = })`: node kinds
        // (`"custom:<kind>"`, or `{ name =, override = }`), directives and
        // roles.
        methods.add_method_mut("defines", |_, this, defines: Table| {
            let mut value = to_json(&Value::Table(defines))?;
            if let Some(nodes) = value.get_mut("nodes").and_then(Json::as_array_mut) {
                for node in nodes {
                    if let Json::String(name) = node {
                        *node = serde_json::json!({ "name": name });
                    }
                }
            }
            let defines: Defines = serde_json::from_value(value)
                .map_err(|e| Error::runtime(format!("invalid definitions: {e}")))?;
            this.inner.defines = Some(defines);
            Ok(())
        });
        // `plugin:command(name, summary, function(args, cwd, ctx) return code
        // end)`: declares a command; nil is exit code 0. A fourth argument
        // `{ each = true }` is for a command about the plugin's own part of
        // a project: lsdocs runs it for each of several plugins that offer
        // it and say so.
        methods.add_method_mut(
            "command",
            |lua, this, (name, summary, func, options): (String, String, Function, Option<Table>)| {
                let each: Option<bool> = match options {
                    Some(options) => options.get("each")?,
                    None => None,
                };
                if !lsdocs_plugin_sdk::protocol::valid_command_name(&name) {
                    return Err(Error::runtime(format!(
                        "the command name `{name}` is not valid (lowercase letters, digits \
                         and `-`, starting with a letter)"
                    )));
                }
                if this.inner.commands.iter().any(|(c, _)| c.name == name) {
                    return Err(Error::runtime(format!("two commands are named `{name}`")));
                }
                let call = lua.create_function(move |_, (params, ctx): (Table, Value)| {
                    let args: Value = params.get("args")?;
                    let cwd: String = params.get("cwd")?;
                    func.call::<Value>((args, cwd, ctx))
                })?;
                this.inner.commands.push((
                    CommandSpec { name, summary, each: each.unwrap_or_default() },
                    Arc::new(LuaCommand(lua_handler(lua, call)?)),
                ));
                Ok(())
            },
        );
        methods.add_method("capabilities", |lua, this, ()| {
            let caps = this.inner.clone().into_plugin().capabilities();
            let caps = serde_json::to_value(caps).map_err(Error::external)?;
            to_lua(lua, &caps)
        });
        // `plugin:main()`: the program's command line over the global `arg`
        // (arg[1..n]); returns the exit code, for `os.exit(plugin:main())`.
        methods.add_method("main", |lua, this, ()| {
            let mut args = Vec::new();
            if let Ok(arg) = lua.globals().get::<Table>("arg") {
                for value in arg.sequence_values::<String>() {
                    args.push(value?.into());
                }
            }
            let plugin = this.inner.clone().into_plugin();
            let code = with_state(lua, || lsdocs_plugin_sdk::main_code(plugin, args));
            // An exit status holds 0..=255; anything else would wrap (256 is
            // 0, a success, on Unix), so it fails as the other bindings do.
            Ok(if (0..=255).contains(&code) { code } else { 1 })
        });
        methods.add_method("serve", |lua, this, ()| {
            let plugin = this.inner.clone().into_plugin();
            let rt = runtime()?;
            with_state(lua, || rt.block_on(lsdocs_plugin_sdk::serve(plugin)))
                .map_err(Error::external)
        });
    }
}

/// Fails unless `items` is a list of tables (data items).
fn check_items(what: &str, items: &Value) -> Result<()> {
    let ok = match items {
        Value::Table(t) => t
            .clone()
            .sequence_values::<Value>()
            .all(|v| matches!(v, Ok(Value::Table(_)))),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(Error::runtime(format!(
            "{what} is a list of Node kinds, custom(), directive(), role(), metadata(), \
             Collection(), ALL_NODES, DOCUMENTS and FORMAT"
        )))
    }
}

/// The name of a collection given as a `Collection()` item or a string.
fn collection_name(handle: &Value) -> Result<String> {
    let name = match handle {
        Value::String(s) => Some(s.to_str()?.to_owned()),
        Value::Table(t) => t
            .get::<Option<Table>>("collection")?
            .map(|c| c.get::<Option<String>>("name"))
            .transpose()?
            .flatten(),
        _ => None,
    };
    name.ok_or_else(|| Error::runtime("expected a Collection or a collection name"))
}

/// The plugin's stash: its directory for files it makes during the build.
struct LuaStash {
    ctx: Context,
}

impl UserData for LuaStash {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        // The stash directory, or nil if the session has none.
        fields.add_field_method_get("dir", |_, this| {
            Ok(this
                .ctx
                .stash()
                .dir()
                .map(|d| d.to_string_lossy().into_owned()))
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // `stash:write(path, data)`: writes `data` (a string) to `path`
        // (relative, inside the stash); returns the file content naming it,
        // `{ stash = path }`.
        methods.add_method(
            "write",
            |lua, this, (path, data): (String, mlua::LuaString)| {
                let value =
                    lsdocs_plugin_sdk_bindings::stash_write(&this.ctx, &path, &data.as_bytes())
                        .map_err(Error::runtime)?;
                to_lua(lua, &value)
            },
        );
        // `stash:read(content)`: the bytes of a file entry's content, as a
        // string.
        methods.add_method("read", |lua, this, file: Value| {
            let content: FileContent = serde_json::from_value(to_json(&file)?)
                .map_err(|e| Error::runtime(format!("invalid file content: {e}")))?;
            let bytes = this
                .ctx
                .stash()
                .read(&lsdocs_plugin_sdk::shape::File(content))
                .map_err(|e| Error::runtime(e.to_string()))?;
            lua.create_string(&bytes)
        });
    }
}

/// What a handler receives alongside its params.
struct LuaContext {
    ctx: Context,
    events: Events,
}

impl LuaContext {
    fn queue(&self, event: Event) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }

    fn log(&self, level: &str, message: String) -> Result<()> {
        let level: LogLevel = serde_json::from_value(Json::String(level.into()))
            .map_err(|_| Error::runtime(format!("unknown log level {level:?}")))?;
        self.queue(Event::Log(LogParams { level, message }));
        Ok(())
    }
}

impl UserData for LuaContext {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        // The project being built: `root`, `source_dir`, `files`.
        fields.add_field_method_get("project", |lua, this| {
            let project = serde_json::to_value(this.ctx.project()).map_err(Error::external)?;
            to_lua(lua, &project)
        });
        // The site the project renders to: `title`, `base_url`.
        fields.add_field_method_get("site", |lua, this| {
            let site = serde_json::to_value(&*this.ctx.site()).map_err(Error::external)?;
            to_lua(lua, &site)
        });
        // Each of the plugin's `config_files` (as resolved) mapped to its
        // text; a missing file is nil.
        fields.add_field_method_get("settings", |lua, this| to_lua(lua, this.ctx.settings()));
        // `dir` (the project's `.config/`) and `name` (the plugin's name in
        // the project config).
        fields.add_field_method_get("config", |lua, this| {
            let config = serde_json::to_value(this.ctx.config()).map_err(Error::external)?;
            to_lua(lua, &config)
        });
        // The format of the request, `{ name =, markup = }`. An error in a
        // hook that does not list `FORMAT` in its reads.
        fields.add_field_method_get("format", |lua, this| {
            let format = lsdocs_plugin_sdk_bindings::format(&this.ctx).map_err(Error::runtime)?;
            to_lua(lua, &format)
        });
        // For a renderer: the files that what plugins drew on the page
        // names.
        fields.add_field_method_get("drawn_files", |lua, this| {
            let files =
                lsdocs_plugin_sdk_bindings::drawn_files(&this.ctx).map_err(Error::runtime)?;
            to_lua(lua, &files)
        });
        // The plugin's stash: its directory for files it makes.
        fields.add_field_method_get("stash", |_, this| {
            Ok(LuaStash {
                ctx: this.ctx.clone(),
            })
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("log", |_, this, (level, message): (String, String)| {
            this.log(&level, message)
        });
        for level in ["debug", "info", "warn", "error"] {
            methods.add_method(level, move |_, this, message: String| {
                this.log(level, message)
            });
        }
        methods.add_method(
            "progress",
            |_, this, (message, percentage): (String, Option<u8>)| {
                this.queue(Event::Progress(ProgressParams {
                    message,
                    percentage,
                }));
                Ok(())
            },
        );
        // The entries of a collection the running hook (or the renderer)
        // declares in its reads: a list of `{ from =, source =, value = }`.
        // `handle` is a `Collection()` or its name.
        methods.add_method("entries", |lua, this, handle: Value| {
            let name = collection_name(&handle)?;
            let value =
                lsdocs_plugin_sdk_bindings::entries(&this.ctx, &name).map_err(Error::runtime)?;
            to_lua(lua, &value)
        });
        // Whether no configured plugin reads a collection this plugin
        // writes: the host drops its entries.
        methods.add_method("is_unread", |_, this, handle: Value| {
            Ok(this.ctx.is_unread_name(&collection_name(&handle)?))
        });
        methods.add_method("diagnostic", |_, this, diagnostic: Value| {
            let diagnostic: Diagnostic = serde_json::from_value(to_json(&diagnostic)?)
                .map_err(|e| Error::runtime(format!("invalid diagnostic: {e}")))?;
            this.queue(Event::Diagnostics(DiagnosticsParams {
                diagnostics: vec![diagnostic],
            }));
            Ok(())
        });
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::runtime(format!("failed to start: {e}")))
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

fn event_value(event: Event) -> serde_json::Result<Json> {
    let (kind, value) = match event {
        Event::Log(p) => ("log", serde_json::to_value(p)),
        Event::Progress(p) => ("progress", serde_json::to_value(p)),
        Event::Diagnostics(p) => ("diagnostics", serde_json::to_value(p)),
    };
    let mut value = value?;
    value["kind"] = Json::String(kind.into());
    Ok(value)
}

fn field<T: serde::de::DeserializeOwned + Default>(
    options: Option<&Table>,
    name: &str,
) -> Result<Option<T>> {
    let Some(options) = options else {
        return Ok(None);
    };
    let value: Value = options.get(name)?;
    if value.is_nil() {
        return Ok(None);
    }
    serde_json::from_value(to_json(&value)?)
        .map(Some)
        .map_err(|e| Error::runtime(format!("invalid {name}: {e}")))
}

/// Binary output (a list of byte values in JSON) as a Lua string.
fn output_as_string(lua: &Lua, json: &Json, table: &Table) -> Result<()> {
    if let Some(Json::Array(bytes)) = json.get("output") {
        let bytes: Vec<u8> = bytes
            .iter()
            .filter_map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
            .collect();
        table.set("output", lua.create_string(&bytes)?)?;
    }
    Ok(())
}

/// The plugin and its session, as `initialize` would set them up, for
/// `call` and `run`, from `options`: `project`, `site`, `settings` (used as
/// given; otherwise the plugin reads its `config_files`), `config` and
/// `stash` (the stash directory).
fn session(plugin: &LuaPlugin, options: Option<&Table>) -> Result<(Plugin, Setup)> {
    let init = InitializeParams {
        protocol_version: PROTOCOL_VERSION.into(),
        project: field::<ProjectInfo>(options, "project")?.unwrap_or_default(),
        site: field::<SiteInfo>(options, "site")?.unwrap_or_default(),
        config: field::<ConfigInfo>(options, "config")?.unwrap_or_default(),
        stash: field::<String>(options, "stash")?.unwrap_or_default(),
        ..InitializeParams::default()
    };
    let settings: Option<Json> = field(options, "settings")?;
    let sdk_plugin = plugin.inner.clone().into_plugin();
    let setup = match settings {
        Some(settings) => Setup::with_settings(init, settings),
        None => sdk_plugin.setup(&init).map_err(Error::runtime)?,
    };
    Ok((sdk_plugin, setup))
}

fn events_value(lua: &Lua, recorder: &Recorder) -> Result<Value> {
    let events: Vec<Json> =
        std::mem::take(&mut *recorder.0.lock().unwrap_or_else(PoisonError::into_inner))
            .into_iter()
            .map(event_value)
            .collect::<serde_json::Result<_>>()
            .map_err(Error::external)?;
    to_lua(lua, &Json::Array(events))
}

/// `lsdocs_plugin.call(plugin, method, params, options)`: runs one of the
/// plugin's handlers in-process, as the host would, and returns `result,
/// events`. For tests. `options`: those of [`session`], and `collections`
/// (the entries delivered before the call, by collection name, each
/// `{ from =, source =, value = }`, `from` defaulting to `"test"`). The
/// `format` of `params` may be its name alone.
fn call(
    lua: &Lua,
    plugin: &LuaPlugin,
    method: &str,
    params: Value,
    options: Option<Table>,
) -> Result<MultiValue> {
    let params = to_json(&params)?;
    let options = options.as_ref();
    let collections: Json = field(options, "collections")?.unwrap_or_default();
    let (sdk_plugin, setup) = session(plugin, options)?;
    let recorder = Arc::new(Recorder::default());
    let ctx = Context::new(recorder.clone(), &setup);
    let rt = runtime()?;
    let result = with_state(lua, || {
        rt.block_on(lsdocs_plugin_sdk_bindings::request(
            &sdk_plugin,
            &ctx,
            &setup,
            method,
            params,
            collections,
        ))
    });
    let result = result.map_err(Error::runtime)?;
    let result_lua = to_lua(lua, &result)?;
    // Render output back as a string (it is bytes).
    if let Value::Table(t) = &result_lua
        && method == "render"
    {
        output_as_string(lua, &result, t)?;
    }
    Ok(MultiValue::from_vec(vec![
        result_lua,
        events_value(lua, &recorder)?,
    ]))
}

/// `lsdocs_plugin.run(plugin, documents, options)`: runs every hook of the
/// plugin over `documents` in-process, as the host would, and returns
/// `run, events`: `run` is `{ documents =, diagnostics =, collections = }`.
/// For tests; `options` are those of [`session`].
fn run(
    lua: &Lua,
    plugin: &LuaPlugin,
    documents: Value,
    options: Option<Table>,
) -> Result<MultiValue> {
    let documents = to_json(&documents)?;
    let (sdk_plugin, setup) = session(plugin, options.as_ref())?;
    let recorder = Arc::new(Recorder::default());
    let ctx = Context::new(recorder.clone(), &setup);
    let rt = runtime()?;
    let result = with_state(lua, || {
        rt.block_on(lsdocs_plugin_sdk_bindings::run(
            &sdk_plugin,
            &ctx,
            documents,
        ))
    })
    .map_err(Error::runtime)?;
    Ok(MultiValue::from_vec(vec![
        to_lua(lua, &result)?,
        events_value(lua, &recorder)?,
    ]))
}

/// Checks a data item in wire form.
fn check_data(item: Json) -> Result<()> {
    lsdocs_plugin_sdk_bindings::data_item(item)
        .map(|_| ())
        .map_err(Error::runtime)
}

/// A table `{ key = value }`, as a hook's `reads` and `writes` hold.
fn item(lua: &Lua, key: &str, value: impl mlua::IntoLua) -> Result<Table> {
    let t = lua.create_table()?;
    t.set(key, value)?;
    Ok(t)
}

/// The hook API of the module table: `Scope`, `Stage`, `Priority`, `Node` (a member per
/// core node kind), `custom`, `directive`, `role`, `metadata`, `Collection`,
/// `ALL_NODES`, `DOCUMENTS`, `FORMAT`, `PAGES`, `FILES` and `bytes`.
fn hooks_api(lua: &Lua, m: &Table, object_mt: &Table) -> Result<()> {
    let scope = lua.create_table()?;
    scope.set("DOCUMENT", "document")?;
    scope.set("PROJECT", "project")?;
    m.set("Scope", scope)?;
    let stage = lua.create_table()?;
    for name in ["generate", "draft", "edit", "layout", "index", "audit"] {
        stage.set(name.to_uppercase(), name)?;
    }
    m.set("Stage", stage)?;
    let priority = lua.create_table()?;
    for (name, value) in [
        ("FIRST", Priority::FIRST),
        ("EARLY", Priority::EARLY),
        ("NORMAL", Priority::NORMAL),
        ("LATE", Priority::LATE),
        ("LAST", Priority::LAST),
    ] {
        priority.set(name, value)?;
    }
    m.set("Priority", priority)?;
    // From the Rust SDK's list, so the two cannot drift apart.
    let node = lua.create_table()?;
    for kind in Kind::ALL {
        node.set(kind.name().to_uppercase(), item(lua, "node", kind.name())?)?;
    }
    m.set("Node", node)?;
    m.set(
        "custom",
        lua.create_function(|lua, kind: String| {
            let name = format!("custom:{kind}");
            check_data(serde_json::json!({ "node": name }))?;
            item(lua, "node", name)
        })?,
    )?;
    for key in ["directive", "role", "metadata"] {
        m.set(
            key,
            lua.create_function(move |lua, name: String| {
                check_data(serde_json::json!({ key: name }))?;
                item(lua, key, name)
            })?,
        )?;
    }
    // `Collection(name, shape)`: a named collection whose entries fit
    // `shape` (the protocol's shape: "string", `{ list = "integer" }`,
    // `{ record = { n = { optional = "integer" } } }`, ...; default "any").
    let collection = |lua: &Lua, name: String, shape: Json| -> Result<Table> {
        check_data(serde_json::json!({ "collection": { "name": name, "shape": shape } }))?;
        let inner = lua.create_table()?;
        inner.set("name", name)?;
        inner.set("shape", to_lua(lua, &shape)?)?;
        item(lua, "collection", inner)
    };
    m.set(
        "Collection",
        lua.create_function(move |lua, (name, shape): (String, Value)| {
            let shape = if shape.is_nil() {
                Json::String("any".into())
            } else {
                to_json(&shape)?
            };
            collection(lua, name, shape)
        })?,
    )?;
    let shape = |s| serde_json::to_value(s).map_err(Error::external);
    m.set(
        "PAGES",
        collection(
            lua,
            "pages".into(),
            shape(lsdocs_plugin_sdk::protocol::pages_shape())?,
        )?,
    )?;
    m.set(
        "FILES",
        collection(
            lua,
            "files".into(),
            shape(lsdocs_plugin_sdk::protocol::files_shape())?,
        )?,
    )?;
    m.set("ALL_NODES", item(lua, "node", "*")?)?;
    // `documents` is an (empty) map.
    let empty = lua.create_table()?;
    empty.set_metatable(Some(object_mt.clone()))?;
    m.set("DOCUMENTS", item(lua, "documents", empty.clone())?)?;
    // The format the hook runs for (as a read), for `ctx.format`.
    m.set("FORMAT", item(lua, "format", empty)?)?;
    // `bytes(s)`: the bytes of a string as a list of byte values, for a
    // file entry's `{ bytes = ... }`.
    m.set(
        "bytes",
        lua.create_function(|lua, s: mlua::LuaString| {
            lua.create_sequence_from(s.as_bytes().iter().copied())
        })?,
    )?;
    Ok(())
}

/// The module table.
///
/// # Errors
///
/// If Lua cannot allocate the table or its functions.
pub fn open(lua: &Lua) -> Result<Table> {
    let m = lua.create_table()?;
    m.set("version", env!("CARGO_PKG_VERSION"))?;
    m.set("PROTOCOL_VERSION", PROTOCOL_VERSION)?;
    m.set("null", Value::NULL)?;
    m.set(
        "plugin",
        lua.create_function(
            |_, (name, version, options): (String, Option<String>, Option<Table>)| {
                let config_files: Vec<String> =
                    field(options.as_ref(), "config_files")?.unwrap_or_default();
                Ok(LuaPlugin {
                    inner: DynamicPlugin {
                        name,
                        version: version.unwrap_or_else(|| "0.0.0".to_owned()),
                        // Handlers share one Lua state: one at a time.
                        max_concurrency: Some(1),
                        config_files,
                        ..DynamicPlugin::default()
                    },
                })
            },
        )?,
    )?;
    let object_mt = lua.create_table()?;
    object_mt.set("__name", OBJECT)?;
    hooks_api(lua, &m, &object_mt)?;
    m.set(
        "object",
        lua.create_function(move |lua, t: Option<Table>| {
            let t = match t {
                Some(t) => t,
                None => lua.create_table()?,
            };
            t.set_metatable(Some(object_mt.clone()))?;
            Ok(t)
        })?,
    )?;
    m.set(
        "call",
        lua.create_function(
            |lua,
             (plugin, method, params, options): (
                mlua::UserDataRef<LuaPlugin>,
                String,
                Value,
                Option<Table>,
            )| { call(lua, &plugin, &method, params, options) },
        )?,
    )?;
    m.set(
        "run",
        lua.create_function(
            |lua,
             (plugin, documents, options): (
                mlua::UserDataRef<LuaPlugin>,
                Value,
                Option<Table>,
            )| { run(lua, &plugin, documents, options) },
        )?,
    )?;
    Ok(m)
}

/// The entry point an external interpreter calls (`luaopen_lsdocs_plugin`).
#[cfg(feature = "module")]
#[mlua::lua_module(name = "lsdocs_plugin")]
fn luaopen(lua: &Lua) -> Result<Table> {
    open(lua)
}

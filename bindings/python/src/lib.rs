//! Native part of the `lsdocs_plugin` Python package.
//!
//! The Python-facing API lives in `python/lsdocs_plugin/__init__.py`; this
//! module provides the pieces it wraps:
//!
//! - `NativePlugin`: a plugin definition holding Python callables.
//! - `Context`: what handlers receive alongside their params, and
//!   `Stash`, its `stash`.
//! - `serve(plugin)`: runs the plugin until the host is done with it;
//!   `main(plugin, args)`: the program's command line (see the SDK's `main`).
//! - `command_over_pipe(...)`: runs one command as the host does, for tests.
//! - `call(plugin, method, params, ...)`: runs one handler in-process with a
//!   fake host, for tests; `run(plugin, documents, ...)` runs every hook.
//!
//! Handlers run on a blocking thread holding the GIL, one at a time
//! (`max_concurrency` defaults to 1), while the protocol runs in Rust with
//! the GIL released.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_plugin_sdk::protocol::{
    Builtins, CommandParams, CommandSpec, Data, Defines, Diagnostic, FileContent,
    HookDocumentParams, HookProjectParams, InitializeParams, LogLevel, PROTOCOL_VERSION,
    ParseParams, ProjectInfo, RenderParams, SiteInfo,
};
use lsdocs_plugin_sdk::{
    BoxFuture, CommandHandler, Context, Event, EventSink, Kind, Plugin, Setup,
};
use lsdocs_plugin_sdk_bindings::{DynamicPlugin, Handler, Value};
use pyo3::exceptions::{PyRuntimeError, PySystemExit, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

/// Converts a Python value to JSON-like data. Bytes become a list of byte
/// values, which is how the protocol's binary fields read from JSON.
fn to_value(obj: &Bound<'_, PyAny>) -> PyResult<Value> {
    if obj.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(b) = obj.cast::<PyBool>() {
        return Ok(Value::Bool(b.is_true()));
    }
    if obj.is_instance_of::<PyInt>() {
        if let Ok(n) = obj.extract::<i64>() {
            return Ok(n.into());
        }
        if let Ok(n) = obj.extract::<u64>() {
            return Ok(n.into());
        }
        return Err(PyValueError::new_err("integer out of range"));
    }
    if let Ok(f) = obj.cast::<PyFloat>() {
        return serde_json::Number::from_f64(f.value())
            .map(Value::Number)
            .ok_or_else(|| PyValueError::new_err("NaN and infinity are not supported"));
    }
    if let Ok(s) = obj.cast::<PyString>() {
        return Ok(Value::String(s.to_str()?.to_owned()));
    }
    if let Ok(b) = obj.cast::<PyBytes>() {
        return Ok(Value::Array(
            b.as_bytes().iter().map(|&x| x.into()).collect(),
        ));
    }
    if let Ok(d) = obj.cast::<PyDict>() {
        let mut map = serde_json::Map::new();
        for (k, v) in d.iter() {
            let key = k
                .cast::<PyString>()
                .map_err(|_| PyTypeError::new_err("dictionary keys must be strings"))?
                .to_str()?
                .to_owned();
            map.insert(key, to_value(&v)?);
        }
        return Ok(Value::Object(map));
    }
    if let Ok(l) = obj.cast::<PyList>() {
        return l
            .iter()
            .map(|v| to_value(&v))
            .collect::<PyResult<_>>()
            .map(Value::Array);
    }
    if let Ok(t) = obj.cast::<PyTuple>() {
        return t
            .iter()
            .map(|v| to_value(&v))
            .collect::<PyResult<_>>()
            .map(Value::Array);
    }
    Err(PyTypeError::new_err(format!(
        "cannot send a value of type {} to lsdocs",
        obj.get_type().name()?
    )))
}

fn to_py<'py>(py: Python<'py>, value: &Value) -> PyResult<Bound<'py, PyAny>> {
    pythonize::pythonize(py, value).map_err(|e| PyValueError::new_err(e.to_string()))
}

/// Formats a Python exception with its traceback, for the host to show.
fn describe(py: Python<'_>, err: PyErr) -> String {
    let traceback = err
        .traceback(py)
        .and_then(|tb| tb.format().ok())
        .unwrap_or_default();
    format!("{err}\n{traceback}").trim_end().to_owned()
}

/// Wraps a Python callable `(params, ctx) -> result` as a handler.
fn py_handler(func: Py<PyAny>) -> Handler {
    let func = Arc::new(func);
    Arc::new(
        move |value: Value, ctx: Context| -> BoxFuture<'static, Result<Value, String>> {
            let func = func.clone();
            Box::pin(async move {
                let handle = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || {
                    Python::attach(|py| {
                        let params = to_py(py, &value).map_err(|e| describe(py, e))?;
                        let ctx =
                            Py::new(py, PyContext { ctx, handle }).map_err(|e| describe(py, e))?;
                        let result = func.call1(py, (params, ctx)).map_err(|e| describe(py, e))?;
                        to_value(result.bind(py)).map_err(|e| describe(py, e))
                    })
                })
                .await
                .map_err(|e| format!("handler task failed: {e}"))?
            })
        },
    )
}

/// A Python callable `(args, cwd, ctx) -> int` as a command handler. An
/// exception is printed to stderr and makes the exit code 1.
struct PyCommand(Py<PyAny>);

impl CommandHandler for PyCommand {
    fn run(&self, args: Vec<String>, cwd: PathBuf, ctx: &Context) -> i32 {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!("lsdocs_plugin: a command ran outside a runtime");
            return 1;
        };
        Python::attach(|py| {
            let run = || -> PyResult<i32> {
                let ctx = Py::new(
                    py,
                    PyContext {
                        ctx: ctx.clone(),
                        handle,
                    },
                )?;
                let cwd = cwd.to_string_lossy().into_owned();
                self.0.call1(py, (args, cwd, ctx))?.extract::<i32>(py)
            };
            run().unwrap_or_else(|err| {
                if err.is_instance_of::<PySystemExit>(py) {
                    return system_exit_code(py, &err);
                }
                err.print(py);
                1
            })
        })
    }
}

/// The exit code a `SystemExit` stands for, as Python's own exit gives it:
/// `None` is 0, an int is itself (1 if it is out of range), and anything
/// else is printed to stderr and is 1. Printing a `SystemExit` with
/// `PyErr::print` would end the whole process instead, before the host
/// gets the command's result.
fn system_exit_code(py: Python<'_>, err: &PyErr) -> i32 {
    let Ok(code) = err.value(py).getattr("code") else {
        return 1;
    };
    if code.is_none() {
        return 0;
    }
    if code.is_instance_of::<PyInt>() {
        return code.extract::<i32>().unwrap_or(1);
    }
    match code.str() {
        Ok(text) => eprintln!("{}", text.to_string_lossy()),
        Err(e) => e.print(py),
    }
    1
}

/// A plugin definition. Use `lsdocs_plugin.Plugin` rather than this class.
#[pyclass(module = "lsdocs_plugin._native")]
struct NativePlugin {
    inner: DynamicPlugin,
}

#[pymethods]
impl NativePlugin {
    #[new]
    #[pyo3(signature = (name, version, max_concurrency = Some(1), config_files = Vec::new()))]
    fn new(
        name: String,
        version: String,
        max_concurrency: Option<u32>,
        config_files: Vec<String>,
    ) -> Self {
        Self {
            inner: DynamicPlugin {
                name,
                version,
                max_concurrency,
                config_files,
                ..DynamicPlugin::default()
            },
        }
    }

    /// Sets the parser; `builtins` is a `Builtins` dict (`directives`,
    /// `roles`).
    #[pyo3(signature = (extensions, func, builtins = None))]
    fn set_parse(
        &mut self,
        extensions: Vec<String>,
        func: Py<PyAny>,
        builtins: Option<Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        if let Some(builtins) = builtins {
            self.inner.builtins = serde_json::from_value::<Builtins>(to_value(&builtins)?)
                .map_err(|e| PyValueError::new_err(format!("invalid builtins: {e}")))?;
        }
        self.inner.parse = Some((extensions, py_handler(func)));
        Ok(())
    }

    /// Sets the renderer; `reads` and `writes` are lists of collection
    /// items.
    #[pyo3(signature = (formats, func, reads = Vec::new(), writes = Vec::new()))]
    fn set_render(
        &mut self,
        formats: Vec<String>,
        func: Py<PyAny>,
        reads: Vec<Bound<'_, PyAny>>,
        writes: Vec<Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let items = |list: Vec<Bound<'_, PyAny>>| -> PyResult<Vec<Data>> {
            list.iter()
                .map(|d| {
                    lsdocs_plugin_sdk_bindings::data_item(to_value(d)?)
                        .map_err(PyValueError::new_err)
                })
                .collect()
        };
        let (reads, writes) = (items(reads)?, items(writes)?);
        lsdocs_plugin_sdk::hooks::check_render(&reads, &writes).map_err(PyValueError::new_err)?;
        self.inner.render_reads = reads;
        self.inner.render_writes = writes;
        self.inner.render = Some((formats, py_handler(func)));
        Ok(())
    }

    /// Declares a hook: `decl` is a `HookDecl` as a dict.
    fn add_hook(&mut self, decl: Bound<'_, PyAny>, func: Py<PyAny>) -> PyResult<()> {
        let decl = lsdocs_plugin_sdk_bindings::hook_decl(to_value(&decl)?)
            .map_err(PyValueError::new_err)?;
        self.inner.hooks.push((decl, py_handler(func)));
        Ok(())
    }

    /// Sets what the plugin defines: `Defines` as a dict.
    fn set_defines(&mut self, defines: Bound<'_, PyAny>) -> PyResult<()> {
        let defines: Defines = serde_json::from_value(to_value(&defines)?)
            .map_err(|e| PyValueError::new_err(format!("invalid definitions: {e}")))?;
        self.inner.defines = Some(defines);
        Ok(())
    }

    /// Adds a command: `func(args, cwd, ctx)` returns the exit code.
    fn add_command(&mut self, name: String, summary: String, func: Py<PyAny>) -> PyResult<()> {
        if !lsdocs_plugin_sdk::protocol::valid_command_name(&name) {
            return Err(PyValueError::new_err(format!(
                "the command name `{name}` is not valid (lowercase letters, digits and `-`, \
                 starting with a letter)"
            )));
        }
        if self.inner.commands.iter().any(|(c, _)| c.name == name) {
            return Err(PyValueError::new_err(format!(
                "two commands are named `{name}`"
            )));
        }
        self.inner
            .commands
            .push((CommandSpec { name, summary }, Arc::new(PyCommand(func))));
        Ok(())
    }

    /// The capabilities the plugin will report to the host.
    fn capabilities<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let caps = self.inner.clone().into_plugin().capabilities();
        let caps = serde_json::to_value(caps).map_err(|e| PyValueError::new_err(e.to_string()))?;
        to_py(py, &caps)
    }
}

/// What a handler receives alongside its params.
#[pyclass(name = "Context", module = "lsdocs_plugin._native")]
struct PyContext {
    ctx: Context,
    handle: tokio::runtime::Handle,
}

impl PyContext {
    fn send(&self, py: Python<'_>, event: Event) {
        let ctx = self.ctx.clone();
        py.detach(|| {
            self.handle.block_on(async move {
                match event {
                    Event::Log(p) => ctx.log(p.level, p.message).await,
                    Event::Progress(p) => ctx.progress(p.message, p.percentage).await,
                    Event::Diagnostics(d) => {
                        for diagnostic in d.diagnostics {
                            ctx.diagnostic(diagnostic).await;
                        }
                    }
                }
            });
        });
    }
}

#[pymethods]
impl PyContext {
    /// The project being built: `root`, `source_dir`, `files`.
    #[getter]
    fn project<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let project = serde_json::to_value(self.ctx.project())
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        to_py(py, &project)
    }

    /// The site the project renders to: `title`, `base_url`.
    #[getter]
    fn site<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let site = serde_json::to_value(&*self.ctx.site())
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        to_py(py, &site)
    }

    /// The plugin's settings: each of its `config_files` (as resolved)
    /// mapped to its text, or None if missing.
    #[getter]
    fn settings<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        to_py(py, self.ctx.settings())
    }

    /// Where the settings are: `dir` (the project's `.config/`) and `name`
    /// (the plugin's name in the project config).
    #[getter]
    fn config<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let config = serde_json::to_value(self.ctx.config())
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        to_py(py, &config)
    }

    /// The entries of a collection the running hook (or the renderer)
    /// declares in its reads: a list of `{"from", "source"?, "value"}`.
    /// `collection` is a `Collection` or its name.
    fn entries<'py>(
        &self,
        py: Python<'py>,
        collection: Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let name = collection_name(&collection)?;
        let value = lsdocs_plugin_sdk_bindings::entries(&self.ctx, &name)
            .map_err(PyRuntimeError::new_err)?;
        to_py(py, &value)
    }

    /// Whether no configured plugin reads `collection` (a `Collection` or
    /// its name), which this plugin writes: the host drops its entries.
    fn is_unread(&self, collection: Bound<'_, PyAny>) -> PyResult<bool> {
        Ok(self.ctx.is_unread_name(&collection_name(&collection)?))
    }

    /// The plugin's stash: its directory for files it makes.
    #[getter]
    fn stash(&self) -> PyStash {
        PyStash {
            ctx: self.ctx.clone(),
        }
    }

    /// Sends a log line: level is "error", "warn", "info", "debug" or "trace".
    fn log(&self, py: Python<'_>, level: &str, message: String) -> PyResult<()> {
        let level: LogLevel = serde_json::from_value(Value::String(level.into()))
            .map_err(|_| PyValueError::new_err(format!("unknown log level {level:?}")))?;
        self.send(
            py,
            Event::Log(lsdocs_plugin_sdk::protocol::LogParams { level, message }),
        );
        Ok(())
    }

    fn debug(&self, py: Python<'_>, message: String) -> PyResult<()> {
        self.log(py, "debug", message)
    }

    fn info(&self, py: Python<'_>, message: String) -> PyResult<()> {
        self.log(py, "info", message)
    }

    fn warn(&self, py: Python<'_>, message: String) -> PyResult<()> {
        self.log(py, "warn", message)
    }

    /// Reports progress, optionally with a percentage (0-100).
    #[pyo3(signature = (message, percentage = None))]
    fn progress(&self, py: Python<'_>, message: String, percentage: Option<u8>) {
        self.send(
            py,
            Event::Progress(lsdocs_plugin_sdk::protocol::ProgressParams {
                message,
                percentage,
            }),
        );
    }

    /// Reports a diagnostic dict: `severity`, `message`, and optionally
    /// `source`, `span` and `code`.
    fn diagnostic(&self, py: Python<'_>, diagnostic: Bound<'_, PyAny>) -> PyResult<()> {
        let diagnostic: Diagnostic = serde_json::from_value(to_value(&diagnostic)?)
            .map_err(|e| PyValueError::new_err(format!("invalid diagnostic: {e}")))?;
        self.send(
            py,
            Event::Diagnostics(lsdocs_plugin_sdk::protocol::DiagnosticsParams {
                diagnostics: vec![diagnostic],
            }),
        );
        Ok(())
    }
}

/// The name of a collection given as a `Collection` (anything with a
/// `name`) or a string.
fn collection_name(collection: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(name) = collection.extract::<String>() {
        return Ok(name);
    }
    collection
        .getattr("name")
        .and_then(|n| n.extract::<String>())
        .map_err(|_| PyTypeError::new_err("expected a Collection or a collection name"))
}

/// The plugin's stash: its directory for files it makes during the build,
/// which file entries name.
#[pyclass(name = "Stash", module = "lsdocs_plugin._native")]
struct PyStash {
    ctx: Context,
}

#[pymethods]
impl PyStash {
    /// The stash directory, or None if the session has none.
    #[getter]
    fn dir(&self) -> Option<String> {
        self.ctx
            .stash()
            .dir()
            .map(|d| d.to_string_lossy().into_owned())
    }

    /// Writes `data` to `path` (relative, `/`-separated, inside the stash)
    /// and returns the file content naming it, `{"stash": path}`.
    fn write<'py>(&self, py: Python<'py>, path: &str, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
        let value = lsdocs_plugin_sdk_bindings::stash_write(&self.ctx, path, data)
            .map_err(PyRuntimeError::new_err)?;
        to_py(py, &value)
    }

    /// The content of a file entry's `content` (`{"stash": path}` or
    /// `{"bytes": [...]}`), as bytes.
    fn read<'py>(&self, py: Python<'py>, file: Bound<'py, PyAny>) -> PyResult<Bound<'py, PyBytes>> {
        let content: FileContent = serde_json::from_value(to_value(&file)?)
            .map_err(|e| PyValueError::new_err(format!("invalid file content: {e}")))?;
        let bytes = self
            .ctx
            .stash()
            .read(&lsdocs_plugin_sdk::shape::File(content))
            .map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(PyBytes::new(py, &bytes))
    }
}

fn runtime() -> PyResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| PyRuntimeError::new_err(format!("failed to start: {e}")))
}

/// Serves `plugin` over stdio (or `LSDOCS_PIPE`) until the host is done.
#[pyfunction]
fn serve(py: Python<'_>, plugin: &NativePlugin) -> PyResult<()> {
    let plugin = plugin.inner.clone().into_plugin();
    let rt = runtime()?;
    py.detach(|| rt.block_on(lsdocs_plugin_sdk::serve(plugin)))
        .map_err(|e| PyRuntimeError::new_err(e.to_string()))
}

/// The program's command line over `args` (without the program's name),
/// returning the exit code; see the SDK's `main`.
#[pyfunction]
fn main(py: Python<'_>, plugin: &NativePlugin, args: Vec<String>) -> i32 {
    let plugin = plugin.inner.clone().into_plugin();
    let args = args.into_iter().map(Into::into).collect();
    py.detach(|| lsdocs_plugin_sdk::main_code(plugin, args))
}

/// A command's exit code, the program's exit status, stdout and stderr.
type CommandOutput<'py> = (i32, Option<i32>, Bound<'py, PyBytes>, Bound<'py, PyBytes>);

/// Starts `argv` with `LSDOCS_PIPE` set and runs the command `name` with
/// `args` in `cwd` over the pipe, as the host does. Returns the command's
/// exit code, the program's exit status (None if killed by a signal), and
/// its stdout and stderr.
#[pyfunction]
fn command_over_pipe<'py>(
    py: Python<'py>,
    argv: Vec<String>,
    name: String,
    args: Vec<String>,
    cwd: String,
) -> PyResult<CommandOutput<'py>> {
    let (program, rest) = argv
        .split_first()
        .ok_or_else(|| PyValueError::new_err("argv is empty"))?;
    let mut command = std::process::Command::new(program);
    command.args(rest);
    let params = CommandParams { name, args, cwd };
    let run = py
        .detach(|| lsdocs_plugin_sdk::testing::command_over_pipe(command, params))
        .map_err(PyRuntimeError::new_err)?;
    Ok((
        run.exit_code,
        run.output.status.code(),
        PyBytes::new(py, &run.output.stdout),
        PyBytes::new(py, &run.output.stderr),
    ))
}

/// Checks a data item in wire form (e.g. `{"node": "heading"}`); raises
/// `ValueError` if it is malformed.
#[pyfunction]
fn check_data(item: Bound<'_, PyAny>) -> PyResult<()> {
    lsdocs_plugin_sdk_bindings::data_item(to_value(&item)?)
        .map(|_| ())
        .map_err(PyValueError::new_err)
}

/// Checks a hook declaration (a `HookDecl` dict); raises `ValueError`,
/// naming the hook, if it lacks `reads` or `writes` or is malformed.
#[pyfunction]
fn check_hook(decl: Bound<'_, PyAny>) -> PyResult<()> {
    lsdocs_plugin_sdk_bindings::hook_decl(to_value(&decl)?)
        .map(|_| ())
        .map_err(PyValueError::new_err)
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
    result: Result<T, lsdocs_plugin_sdk::PluginError>,
) -> Result<Value, String> {
    let value = result.map_err(|e| e.to_string())?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn decode<T: serde::de::DeserializeOwned>(method: &str, value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("invalid {method} params: {e}"))
}

fn from_py<T: serde::de::DeserializeOwned + Default>(
    what: &str,
    value: Option<Bound<'_, PyAny>>,
) -> PyResult<T> {
    match value {
        Some(v) => serde_json::from_value(to_value(&v)?)
            .map_err(|e| PyValueError::new_err(format!("invalid {what}: {e}"))),
        None => Ok(T::default()),
    }
}

/// The plugin and its session, as `initialize` would set them up, for
/// `call` and `run`. Settings given are used as they are; otherwise the
/// plugin reads its `config_files`, as it would at `initialize`.
fn session(
    plugin: &NativePlugin,
    site: Option<Bound<'_, PyAny>>,
    settings: Option<Bound<'_, PyAny>>,
    config: Option<Bound<'_, PyAny>>,
    project: Option<Bound<'_, PyAny>>,
    stash: Option<String>,
) -> PyResult<(Plugin, Setup)> {
    let init = InitializeParams {
        protocol_version: PROTOCOL_VERSION.into(),
        project: from_py::<ProjectInfo>("project", project)?,
        site: from_py::<SiteInfo>("site", site)?,
        config: from_py("config", config)?,
        stash: stash.unwrap_or_default(),
        ..InitializeParams::default()
    };
    let plugin = plugin.inner.clone().into_plugin();
    let setup = match settings {
        Some(s) => Setup::with_settings(init, to_value(&s)?),
        None => plugin.setup(&init).map_err(PyRuntimeError::new_err)?,
    };
    Ok((plugin, setup))
}

fn take_events<'py>(py: Python<'py>, recorder: &Recorder) -> PyResult<Bound<'py, PyAny>> {
    let events: Vec<Value> =
        std::mem::take(&mut *recorder.0.lock().unwrap_or_else(PoisonError::into_inner))
            .into_iter()
            .map(event_value)
            .collect::<serde_json::Result<_>>()
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
    to_py(py, &Value::Array(events))
}

/// Calls one of the plugin's handlers in-process, as the host would, and
/// returns `(result, events)`. For tests; see `lsdocs_plugin.testing`.
// Mirrors the test helper's keyword arguments, one per context field.
#[allow(clippy::too_many_arguments)]
#[pyfunction]
#[pyo3(signature = (plugin, method, params = None, site = None, settings = None, config = None, project = None, collections = None, stash = None))]
fn call<'py>(
    py: Python<'py>,
    plugin: &NativePlugin,
    method: &str,
    params: Option<Bound<'py, PyAny>>,
    site: Option<Bound<'py, PyAny>>,
    settings: Option<Bound<'py, PyAny>>,
    config: Option<Bound<'py, PyAny>>,
    project: Option<Bound<'py, PyAny>>,
    collections: Option<Bound<'py, PyAny>>,
    stash: Option<String>,
) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let collections = match collections {
        Some(c) => to_value(&c)?,
        None => Value::Null,
    };
    let params = match params {
        Some(p) => to_value(&p)?,
        None => Value::Null,
    };
    let (plugin, setup) = session(plugin, site, settings, config, project, stash)?;
    let recorder = Arc::new(Recorder::default());
    let ctx = Context::new(recorder.clone(), &setup);
    let method_name = method.to_owned();
    let rt = runtime()?;
    let result: Result<Value, String> = py.detach(|| {
        rt.block_on(async {
            // Deliver the collections first, as the host does before a hook.
            lsdocs_plugin_sdk_bindings::deliver(&plugin, &ctx, collections).await?;
            match method_name.as_str() {
                "hook/document" => to_json(
                    plugin
                        .hook_document(decode::<HookDocumentParams>("hook/document", params)?, &ctx)
                        .await,
                ),
                "hook/project" => to_json(
                    plugin
                        .hook_project(decode::<HookProjectParams>("hook/project", params)?, &ctx)
                        .await,
                ),
                "initialize" => to_json(Ok(plugin.initialize_result(&setup))),
                "parse" => to_json(
                    plugin
                        .parse(decode::<ParseParams>("parse", params)?, &ctx)
                        .await,
                ),
                "render" => to_json(
                    plugin
                        .render(decode::<RenderParams>("render", params)?, &ctx)
                        .await,
                ),
                other => Err(format!("unknown method {other:?}")),
            }
        })
    });
    let result = result.map_err(PyRuntimeError::new_err)?;
    let result_py = to_py(py, &result)?;
    // Give render output back as bytes.
    if method == "render"
        && let Ok(dict) = result_py.cast::<PyDict>()
        && let Some(Value::Array(bytes)) = result.get("output")
    {
        let bytes: Vec<u8> = bytes
            .iter()
            .filter_map(|b| b.as_u64().map(|b| b as u8))
            .collect();
        dict.set_item("output", PyBytes::new(py, &bytes))?;
    }
    Ok((result_py, take_events(py, &recorder)?))
}

/// Runs every hook of the plugin over `documents` in-process, as the host
/// would, and returns `(run, events)`: `run` is `{"documents",
/// "diagnostics", "collections"}`. For tests; see `lsdocs_plugin.testing`.
#[allow(clippy::too_many_arguments)]
#[pyfunction]
#[pyo3(signature = (plugin, documents, site = None, settings = None, config = None, project = None, stash = None))]
fn run<'py>(
    py: Python<'py>,
    plugin: &NativePlugin,
    documents: Bound<'py, PyAny>,
    site: Option<Bound<'py, PyAny>>,
    settings: Option<Bound<'py, PyAny>>,
    config: Option<Bound<'py, PyAny>>,
    project: Option<Bound<'py, PyAny>>,
    stash: Option<String>,
) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    let documents = to_value(&documents)?;
    let (plugin, setup) = session(plugin, site, settings, config, project, stash)?;
    let recorder = Arc::new(Recorder::default());
    let ctx = Context::new(recorder.clone(), &setup);
    let rt = runtime()?;
    let result = py
        .detach(|| rt.block_on(lsdocs_plugin_sdk_bindings::run(&plugin, &ctx, documents)))
        .map_err(PyRuntimeError::new_err)?;
    Ok((to_py(py, &result)?, take_events(py, &recorder)?))
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<NativePlugin>()?;
    m.add_class::<PyContext>()?;
    m.add_class::<PyStash>()?;
    m.add_function(wrap_pyfunction!(serve, m)?)?;
    m.add_function(wrap_pyfunction!(main, m)?)?;
    m.add_function(wrap_pyfunction!(command_over_pipe, m)?)?;
    m.add_function(wrap_pyfunction!(call, m)?)?;
    m.add_function(wrap_pyfunction!(run, m)?)?;
    m.add_function(wrap_pyfunction!(check_data, m)?)?;
    m.add_function(wrap_pyfunction!(check_hook, m)?)?;
    // The shapes of the host's collections.
    let shape = |s| to_py(m.py(), &serde_json::to_value(s).unwrap_or_default());
    m.add(
        "PAGES_SHAPE",
        shape(lsdocs_plugin_sdk::protocol::pages_shape())?,
    )?;
    m.add(
        "FILES_SHAPE",
        shape(lsdocs_plugin_sdk::protocol::files_shape())?,
    )?;
    m.add("PROTOCOL_VERSION", PROTOCOL_VERSION)?;
    // The core node kinds, as the `type` strings of their nodes.
    m.add(
        "NODE_KINDS",
        Kind::ALL.iter().map(|k| k.name()).collect::<Vec<_>>(),
    )?;
    Ok(())
}

//! Write lsdocs plugins in Rust.
//!
//! A plugin is any of a [`Parser`], a [`Renderer`], definitions
//! ([`Plugin::defines`]) and hooks ([`Plugin::hook`]; see [`hooks`]),
//! bundled into a [`Plugin`] and handed to [`main`]:
//!
//! ```no_run
//! use lsdocs_plugin_sdk::doctree::{Document, Node};
//! use lsdocs_plugin_sdk::protocol::Stage;
//! use lsdocs_plugin_sdk::{Context, DocumentOutput, Hook, Kind, Plugin, PluginResult, Rewrite, RewriteDocument};
//!
//! struct Shout;
//!
//! impl RewriteDocument for Shout {
//!     async fn run(
//!         &self,
//!         doc: &mut Document,
//!         _out: &mut DocumentOutput<Rewrite>,
//!         ctx: &Context,
//!     ) -> PluginResult<()> {
//!         ctx.info("shouting").await;
//!         for node in &mut doc.children {
//!             if let Node::Text(text) = node {
//!                 text.value = text.value.to_uppercase();
//!             }
//!         }
//!         Ok(())
//!     }
//! }
//!
//! fn main() -> std::process::ExitCode {
//!     let shout = Hook::document("shout", Stage::Layout)
//!         .reads_nodes([Kind::Text])
//!         .writes_nodes([Kind::Text]);
//!     lsdocs_plugin_sdk::main(Plugin::new("shout", "0.1.0").hook(shout, Shout))
//! }
//! ```
//!
//! The capabilities sent to the host follow from what the plugin
//! implements. [`main`] speaks the protocol over stdio, or over the pipe in
//! `LSDOCS_PIPE` when the host sets it, and returns when the host says
//! `exit` or closes the connection.
//!
//! With the feature `fonts`, the module `fonts` has what renderers share for
//! fonts from Fontsource or the project.
//!
//! The host can also run a [`Plugin`] in-process, calling [`Plugin::parse`]
//! and friends directly with no serialization.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

// The derive names `::lsdocs_plugin_sdk`, also from inside this crate.
extern crate self as lsdocs_plugin_sdk;

mod cli;
mod command;
pub mod config;
pub mod draw;
#[cfg(feature = "fonts")]
pub mod fonts;
pub mod fragment;
pub mod hooks;
pub mod html;
pub mod links;
pub mod print;
pub mod shape;
/// Derives [`shape::Shaped`] for a collection entry type; see [`shape`].
pub use cli::{main_code, main_with};
pub use command::CommandHandler;
pub use hooks::{
    Collection, DocumentOutput, EntryOf, FILES, Handler, Hook, Inspect, InspectDocument, Kind,
    PAGES, Priority, Project, ProjectOutput, RenderResultExt, Rewrite, RewriteDocument, RunProject,
};
use hooks::{Collections, HookFn, Registered};
pub use lsdocs_plugin_sdk_derive::Shape;
pub use lsdocs_protocol as protocol;
pub use lsdocs_protocol::doctree;
use lsdocs_protocol::doctree::Value;
use lsdocs_protocol::{
    Builtins, Capabilities, CollectionParams, CommandParams, CommandResult, CommandSpec,
    ConfigInfo, Data, Defines, Diagnostic, DiagnosticsParams, DrawParams, DrawResult, Entry,
    FileContent, FileEntry, FormatInfo, HookDecl, HookDocumentParams, HookDocumentResult,
    HookProjectParams, HookProjectResult, HostParseParams, HostRenderParams, InitializeParams,
    InitializeResult, InitializedParams, LogLevel, LogParams, PROTOCOL_VERSION, ParseCapability,
    ParseParams, ParseResult, ProgramInfo, ProgressParams, ProjectInfo, RenderCapability,
    RenderFormat, RenderParams, RenderResult, SiteInfo, Syntax, notification, request,
};
/// Tracing target for wire logs; enable it at TRACE level to log every
/// protocol message.
pub use lsdocs_rpc::trace::TARGET as TRACE_TARGET;
use lsdocs_rpc::transport::{self, Transport, pipe};
use lsdocs_rpc::{ErrorCode, Options, Peer, Router, RpcError};
use serde::de::DeserializeOwned;

/// A boxed, sendable future.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Result of a plugin operation.
pub type PluginResult<T> = Result<T, PluginError>;

/// A plugin operation failed. Any `std::error::Error` converts into it, so
/// `?` works on most errors.
pub struct PluginError {
    message: String,
}

impl PluginError {
    /// Creates an error with the given message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The error message.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl<E: std::error::Error> From<E> for PluginError {
    fn from(e: E) -> Self {
        Self::new(e.to_string())
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Debug for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PluginError({:?})", self.message)
    }
}

// ---------------------------------------------------------------------------
// Plugin traits
// ---------------------------------------------------------------------------

/// Turns source files into documents.
pub trait Parser: Send + Sync + 'static {
    /// File extensions handled, without the dot, e.g. `["md"]`.
    fn extensions(&self) -> Vec<String>;

    /// The directives and roles the format builds in (made from core node
    /// kinds unless a plugin overrides them). None by default.
    fn builtins(&self) -> Builtins {
        Builtins::default()
    }

    /// Parses one file.
    fn parse(
        &self,
        params: ParseParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<ParseResult>> + Send;
}

/// Turns documents into output files.
pub trait Renderer: Send + Sync + 'static {
    /// The output formats produced, e.g. `vec!["html".into()]`.
    fn formats(&self) -> Vec<RenderFormat>;

    /// The collections the renderer reads, complete before it renders
    /// (build them with [`Collection::data`]). None by default.
    fn reads(&self) -> Vec<Data> {
        Vec::new()
    }

    /// The collections the renderer writes entries to, with
    /// [`RenderResultExt::add`]. None by default.
    fn writes(&self) -> Vec<Data> {
        Vec::new()
    }

    /// The node kinds (`"custom:button"`) that the renderer draws itself
    /// in this session, though their plugins do too. None by default.
    fn draws_itself(&self, ctx: &Context) -> Vec<String> {
        let _ = ctx;
        Vec::new()
    }

    /// Renders one document. What plugins draw (see [`draw`]) already
    /// stands in the place of their nodes; the files it names are
    /// [`Context::drawn_files`].
    fn render(
        &self,
        params: RenderParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderResult>> + Send;
}

// Object-safe versions of the traits, so a Plugin can hold any of them.

trait DynParser: Send + Sync {
    fn extensions(&self) -> Vec<String>;
    fn builtins(&self) -> Builtins;
    fn parse<'a>(
        &'a self,
        params: ParseParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseResult>>;
}

impl<T: Parser> DynParser for T {
    fn extensions(&self) -> Vec<String> {
        Parser::extensions(self)
    }
    fn builtins(&self) -> Builtins {
        Parser::builtins(self)
    }
    fn parse<'a>(
        &'a self,
        params: ParseParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseResult>> {
        Box::pin(Parser::parse(self, params, ctx))
    }
}

trait DynRenderer: Send + Sync {
    fn formats(&self) -> Vec<RenderFormat>;
    fn draws_itself(&self, ctx: &Context) -> Vec<String>;
    fn reads(&self) -> Vec<Data>;
    fn writes(&self) -> Vec<Data>;
    fn render<'a>(
        &'a self,
        params: RenderParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderResult>>;
}

impl<T: Renderer> DynRenderer for T {
    fn formats(&self) -> Vec<RenderFormat> {
        Renderer::formats(self)
    }
    fn draws_itself(&self, ctx: &Context) -> Vec<String> {
        Renderer::draws_itself(self, ctx)
    }
    fn reads(&self) -> Vec<Data> {
        Renderer::reads(self)
    }
    fn writes(&self) -> Vec<Data> {
        Renderer::writes(self)
    }
    fn render<'a>(
        &'a self,
        params: RenderParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderResult>> {
        Box::pin(Renderer::render(self, params, ctx))
    }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

/// A plugin: a name, a version, and any of a parser, a renderer,
/// definitions and hooks.
pub struct Plugin {
    name: String,
    version: String,
    parser: Option<Box<dyn DynParser>>,
    renderer: Option<Box<dyn DynRenderer>>,
    max_concurrency: Option<u32>,
    cache_key: Option<CacheKey>,
    defines: Option<DefinesFn>,
    hooks: Vec<Registered>,
    draws: Vec<draw::Registered>,
    settings: Option<SettingsFn>,
    output_prefix: Option<PrefixFn>,
    commands: Vec<command::Registered>,
    on_shutdown: Option<ShutdownFn>,
}

/// Runs when the host sends `shutdown`.
type ShutdownFn = Box<dyn Fn(&Context) + Send + Sync>;

/// Computes a plugin's cache key from its session's setup.
type CacheKey = Box<dyn Fn(&Setup) -> Option<String> + Send + Sync>;

/// Computes what a plugin defines from its session's setup.
type DefinesFn = Box<dyn Fn(&Setup) -> Defines + Send + Sync>;

/// Computes a plugin's output prefix from its session's setup.
type PrefixFn = Box<dyn Fn(&Setup) -> Result<Option<String>, String> + Send + Sync>;

/// Reads a plugin's settings from `.config/`.
type SettingsFn = Box<dyn Fn(&ConfigInfo) -> Result<config::Loaded, String> + Send + Sync>;

/// A session's setup: the `initialize` params and the settings the
/// plugin's loader read (see [`Plugin::settings`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setup {
    /// The `initialize` params.
    pub params: InitializeParams,
    /// The plugin's settings (null if it reads none).
    pub settings: Value,
    /// The files they came from, for the host's cache keys.
    pub config_files: Vec<String>,
    /// The folder the plugin writes the whole build under (see
    /// [`Plugin::output_prefix`]), if any.
    pub output_prefix: Option<String>,
}

impl Setup {
    /// A setup with these settings, as if a loader had read them (for
    /// tests, and plugins built without a loader).
    pub fn with_settings(params: InitializeParams, settings: Value) -> Self {
        Self {
            params,
            settings,
            config_files: Vec::new(),
            output_prefix: None,
        }
    }
}

impl fmt::Debug for Plugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("capabilities", &self.capabilities())
            .finish()
    }
}

impl Plugin {
    /// A plugin with no capabilities yet.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            parser: None,
            renderer: None,
            max_concurrency: None,
            cache_key: None,
            defines: None,
            hooks: Vec::new(),
            draws: Vec::new(),
            settings: None,
            output_prefix: None,
            commands: Vec::new(),
            on_shutdown: None,
        }
    }

    /// Adds a command: a command-line tool the plugin offers, run as
    /// `lsdocs <name> [args...]` in a project that uses the plugin, or as
    /// `<program> <name> [args...]` (see [`main`]). `summary` is one line
    /// of plain text. Commands are listed in the order they are added;
    /// invalid or duplicate names make [`Plugin::setup`] fail.
    pub fn command(
        self,
        name: impl Into<String>,
        summary: impl Into<String>,
        handler: impl CommandHandler,
    ) -> Self {
        self.add_command(name.into(), summary.into(), false, handler)
    }

    /// Like [`Plugin::command`], for a command about the plugin's own part
    /// of a project, such as the fonts of its output. If more than one
    /// plugin offers the command and all of them declare it this way, the
    /// host runs it for each of them. Else that is an error.
    pub fn command_for_each(
        self,
        name: impl Into<String>,
        summary: impl Into<String>,
        handler: impl CommandHandler,
    ) -> Self {
        self.add_command(name.into(), summary.into(), true, handler)
    }

    fn add_command(
        mut self,
        name: String,
        summary: String,
        each: bool,
        handler: impl CommandHandler,
    ) -> Self {
        self.commands.push(command::Registered {
            spec: CommandSpec {
                name,
                summary,
                each,
            },
            handler: Arc::new(handler),
        });
        self
    }

    /// The commands the plugin offers, in the order they were added.
    pub fn commands(&self) -> Vec<CommandSpec> {
        self.commands.iter().map(|c| c.spec.clone()).collect()
    }

    /// Runs the command `params` names with `ctx`, on this thread: the
    /// handler may block on stdin. Fails if the plugin offers no command
    /// of that name.
    pub fn run_command(
        &self,
        params: CommandParams,
        ctx: &Context,
    ) -> Result<CommandResult, String> {
        command::run(&self.commands, params, ctx)
    }

    /// Adds a hook: its declaration and the handler that runs it. The
    /// handler's trait follows from the declaration ([`Handler`]): an
    /// [`InspectDocument`] for a [`Hook<Inspect>`], a [`RewriteDocument`]
    /// for a [`Hook<Rewrite>`], a [`RunProject`] for a [`Hook<Project>`].
    /// Hooks are declared in the order they are added. Duplicate ids and
    /// malformed names make [`Plugin::setup`] fail.
    pub fn hook<S, H: Handler<S>>(mut self, hook: Hook<S>, handler: H) -> Self {
        self.hooks
            .push(Registered::new(hook, handler.into_hook().0));
        self
    }

    /// Adds a hook declared from the session's setup, as
    /// [`Plugin::defines`] is: so that it can read the directives that the
    /// plugin's settings name, say. `declare` returns a hook with the id
    /// `id`, or `None` to leave it out of the session. It runs again for
    /// each document, so it should be cheap. Without a session
    /// ([`Plugin::capabilities`]) it sees a default [`Setup`], whose
    /// settings are null. Otherwise as [`Plugin::hook`].
    pub fn hook_with<S, H: Handler<S>>(
        mut self,
        id: &str,
        declare: impl Fn(&Setup) -> Option<Hook<S>> + Send + Sync + 'static,
        handler: H,
    ) -> Self {
        self.hooks
            .push(Registered::from_setup(id, declare, handler.into_hook().0));
        self
    }

    /// Adds a hook from a declaration known only at run time, for
    /// value-based bindings. The one `handler` serves every scope: a
    /// project hook runs its [`RunProject`], a document hook its
    /// [`RewriteDocument`] if the declaration writes a node kind or
    /// anything (`writes` omitted counts as anything), else its
    /// [`InspectDocument`]. The names in `decl` are checked by
    /// [`Plugin::setup`], as for [`Plugin::hook`].
    pub fn dynamic_hook<H>(mut self, decl: HookDecl, handler: H) -> Self
    where
        H: InspectDocument + RewriteDocument + RunProject,
    {
        self.hooks.push(Registered::dynamic(decl, handler));
        self
    }

    /// Runs `f` when the host sends `shutdown`, before the plugin answers
    /// it: to stop work the plugin started on its own (child processes, a
    /// thread). The host does not send `shutdown` to a builtin it runs in
    /// its own process.
    pub fn on_shutdown(mut self, f: impl Fn(&Context) + Send + Sync + 'static) -> Self {
        self.on_shutdown = Some(Box::new(f));
        self
    }

    /// Runs the [`Plugin::on_shutdown`] callback, if there is one.
    pub fn shutdown(&self, ctx: &Context) {
        if let Some(f) = &self.on_shutdown {
            f(ctx);
        }
    }

    /// Declares the node kinds, directives and roles the plugin defines
    /// (see [`Capabilities::defines`]), computed from the session's setup
    /// so they may depend on the plugin's settings.
    pub fn defines(mut self, defines: impl Fn(&Setup) -> Defines + Send + Sync + 'static) -> Self {
        self.defines = Some(Box::new(defines));
        self
    }

    /// Draws the nodes of the plugin's kind `custom:<kind>` in `markups`
    /// (`"html"`, `"latex"`, `"typst"`), for every renderer that writes
    /// one of them (see [`draw`]). [`Plugin::defines`] must define the
    /// kind, or [`Plugin::setup`] fails.
    pub fn draw(mut self, kind: &str, markups: &[&str], handler: impl draw::Draw) -> Self {
        self.draws.push(draw::Registered {
            kind: format!("custom:{kind}"),
            markups: markups.iter().map(|&m| m.to_owned()).collect(),
            handler: Box::new(handler),
        });
        self
    }

    /// Adds a parser.
    pub fn parser(mut self, parser: impl Parser) -> Self {
        self.parser = Some(Box::new(parser));
        self
    }

    /// Adds a renderer.
    pub fn renderer(mut self, renderer: impl Renderer) -> Self {
        self.renderer = Some(Box::new(renderer));
        self
    }

    /// Limits how many requests the plugin works on at once.
    pub fn max_concurrency(mut self, n: u32) -> Self {
        self.max_concurrency = Some(n);
        self
    }

    /// Lets the host cache the plugin's results: they depend only on each
    /// request, the project settings, the plugin's name and version and its
    /// settings files. See [`Capabilities::cache`].
    pub fn cacheable(self) -> Self {
        self.cache_key(|_| Some(String::new()))
    }

    /// Lets the host cache the plugin's results, as [`Plugin::cacheable`],
    /// with a key covering any other input the plugin reads, computed from
    /// the session's setup (e.g. a digest of a template file named in the
    /// settings). Returning `None` turns caching off for the session.
    pub fn cache_key(
        mut self,
        key: impl Fn(&Setup) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.cache_key = Some(Box::new(key));
        self
    }

    /// Writes the whole build under a folder of the output, computed from
    /// the session's setup (a version, say): declared as the
    /// `output_prefix` capability. The host joins every plugin's prefix
    /// in config order and tells each plugin the result in `initialized`
    /// ([`Context::site`], [`Context::output_prefix`]). An error, or a
    /// prefix that is not a safe output path, fails `initialize`.
    pub fn output_prefix(
        mut self,
        prefix: impl Fn(&Setup) -> Result<Option<String>, String> + Send + Sync + 'static,
    ) -> Self {
        self.output_prefix = Some(Box::new(prefix));
        self
    }

    /// Reads the plugin's settings at `initialize`, from the project's
    /// `.config/` directory (see [`config`]). The settings are
    /// [`Context::settings`] and [`Setup::settings`]; an error fails
    /// `initialize`.
    pub fn settings(
        mut self,
        loader: impl Fn(&ConfigInfo) -> Result<config::Loaded, String> + Send + Sync + 'static,
    ) -> Self {
        self.settings = Some(Box::new(loader));
        self
    }

    /// The setup of the session `initialize` starts: its params and the
    /// settings the plugin's loader reads. Fails if the settings cannot be
    /// read, if the hooks have duplicate ids or malformed names
    /// (collection names, metadata keys, node kinds, directives, roles),
    /// or if the renderer declares anything but collections.
    pub fn setup(&self, params: &InitializeParams) -> Result<Setup, String> {
        if let Some(renderer) = &self.renderer {
            hooks::check_render(&renderer.reads(), &renderer.writes())?;
            for format in renderer.formats() {
                if !RenderFormat::is_valid_name(&format.name) {
                    return Err(format!(
                        "the format name `{}` is not valid (lowercase letters, digits and `-`, \
                         starting with a letter)",
                        format.name
                    ));
                }
            }
        }
        command::check(&self.commands)?;
        let loaded = match &self.settings {
            Some(loader) => loader(&params.config)?,
            None => config::Loaded::default(),
        };
        let mut setup = Setup {
            params: params.clone(),
            settings: loaded.settings,
            config_files: loaded.files,
            output_prefix: None,
        };
        if let Some(prefix) = &self.output_prefix {
            let prefix = prefix(&setup)?;
            if let Some(p) = &prefix
                && !lsdocs_protocol::shape::is_safe_output_path(p)
            {
                return Err(format!(
                    "the output prefix `{p}` is not a safe relative output path"
                ));
            }
            setup.output_prefix = prefix;
        }
        self.check_hooks(&setup)?;
        self.check_draws(&setup)?;
        Ok(setup)
    }

    /// Fails if the plugin draws a kind it does not define, or one twice
    /// in the same markup.
    fn check_draws(&self, setup: &Setup) -> Result<(), String> {
        if self.draws.is_empty() {
            return Ok(());
        }
        let defines = self.defines_for(setup);
        for (i, draw) in self.draws.iter().enumerate() {
            if !defines.nodes.iter().any(|n| n.name == draw.kind) {
                return Err(format!(
                    "the plugin draws `{}`, which it does not define",
                    draw.kind
                ));
            }
            for markup in &draw.markups {
                if self.draws[..i]
                    .iter()
                    .any(|d| d.kind == draw.kind && d.markups.contains(markup))
                {
                    return Err(format!("`{}` is drawn twice in `{markup}`", draw.kind));
                }
            }
        }
        Ok(())
    }

    /// Fails if the hooks declared for `setup` have duplicate ids or
    /// malformed names, or one's id is not the one it was added with.
    fn check_hooks(&self, setup: &Setup) -> Result<(), String> {
        let mut ids: Vec<&str> = Vec::new();
        for hook in &self.hooks {
            let Some(decl) = (hook.decl)(setup) else {
                continue;
            };
            if decl.id != hook.id {
                return Err(format!(
                    "the hook `{}` is declared with the id `{}`",
                    hook.id, decl.id
                ));
            }
            if ids.contains(&hook.id.as_str()) {
                return Err(format!("two hooks have the id `{}`", hook.id));
            }
            hooks::check_decl(&decl)?;
            ids.push(&hook.id);
        }
        Ok(())
    }

    /// The plugin's name and version.
    pub fn info(&self) -> ProgramInfo {
        ProgramInfo {
            name: self.name.clone(),
            version: self.version.clone(),
        }
    }

    /// What the plugin can do in the session `initialize` starts: its
    /// capabilities, with the hooks declared for its setup, its cache key
    /// and its definitions.
    pub fn capabilities_for(&self, setup: &Setup) -> Capabilities {
        Capabilities {
            cache: self.cache_key.as_ref().and_then(|key| key(setup)),
            hooks: self.hook_decls(setup),
            defines: self.defines_for(setup),
            output_prefix: setup.output_prefix.clone(),
            ..self.fixed_capabilities()
        }
    }

    /// What the plugin can do, derived from the parts it has (without a
    /// cache key or definitions, which depend on the session, and with the
    /// hooks declared for a default [`Setup`]; see
    /// [`Plugin::capabilities_for`]).
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            hooks: self.hook_decls(&Setup::default()),
            ..self.fixed_capabilities()
        }
    }

    /// The capabilities that are the same in every session: without hooks,
    /// definitions, a cache key and an output prefix.
    fn fixed_capabilities(&self) -> Capabilities {
        Capabilities {
            parse: self.parser.as_ref().map(|p| ParseCapability {
                extensions: p.extensions(),
                builtins: p.builtins(),
            }),
            render: self.renderer.as_ref().map(|r| RenderCapability {
                formats: r.formats(),
                reads: r.reads(),
                writes: r.writes(),
            }),
            max_concurrency: self.max_concurrency,
            cache: None,
            hooks: Vec::new(),
            defines: Defines::default(),
            output_prefix: None,
            commands: self.commands(),
        }
    }

    /// The hooks the plugin declares in the session `setup` starts, in the
    /// order they were added.
    pub fn hook_decls(&self, setup: &Setup) -> Vec<HookDecl> {
        self.hooks
            .iter()
            .filter_map(|hook| (hook.decl)(setup))
            .collect()
    }

    /// What the plugin defines in the session `setup` starts.
    fn defines_for(&self, setup: &Setup) -> Defines {
        let mut defines = self
            .defines
            .as_ref()
            .map(|defines| defines(setup))
            .unwrap_or_default();
        for node in &mut defines.nodes {
            for draw in self.draws.iter().filter(|d| d.kind == node.name) {
                node.draws.extend(draw.markups.iter().cloned());
            }
        }
        defines
    }

    /// The hook `id` and its declaration in the session of `ctx`.
    fn find_hook(&self, id: &str, ctx: &Context) -> PluginResult<(&HookFn, HookDecl)> {
        self.hooks
            .iter()
            .filter(|hook| hook.id == id)
            .find_map(|hook| Some((&hook.run, (hook.decl)(&ctx.setup)?)))
            .ok_or_else(|| PluginError::new(format!("this plugin has no hook `{id}`")))
    }

    /// Runs a document hook on one document. Fails if the plugin has no
    /// document hook with that id. An [`Inspect`] hook answers with
    /// `metadata` and `entries`, never `document`; a [`Rewrite`] hook
    /// answers with `document`.
    pub async fn hook_document(
        &self,
        params: HookDocumentParams,
        ctx: &Context,
    ) -> PluginResult<HookDocumentResult> {
        let (run, decl) = self.find_hook(&params.hook, ctx)?;
        let ctx = ctx.working(&decl.reads, &params.format, false);
        match run {
            HookFn::Document(run) => run.run(params.document, &decl, &ctx).await,
            HookFn::Project(_) => Err(PluginError::new(format!(
                "the hook `{}` is a project hook",
                params.hook
            ))),
        }
    }

    /// Runs a project hook. Fails if the plugin has no project hook with
    /// that id.
    pub async fn hook_project(
        &self,
        params: HookProjectParams,
        ctx: &Context,
    ) -> PluginResult<HookProjectResult> {
        let (run, decl) = self.find_hook(&params.hook, ctx)?;
        let ctx = ctx.working(&decl.reads, &params.format, false);
        match run {
            HookFn::Project(run) => run.run(&decl, &ctx).await,
            HookFn::Document(_) => Err(PluginError::new(format!(
                "the hook `{}` is a document hook",
                params.hook
            ))),
        }
    }

    /// Keeps a collection's entries for the hooks and the renderer that
    /// read it in the same format (see [`Context::entries`]), replacing any
    /// entries delivered before under that name.
    pub async fn collection(&self, params: CollectionParams, ctx: &Context) -> PluginResult<()> {
        ctx.collections
            .deliver(&params.format.name, params.name, params.entries);
        Ok(())
    }

    /// Takes in the `initialized` notification: which of the plugin's
    /// collections no configured plugin reads (see [`Context::is_unread`]),
    /// and the site and output prefix as the build writes them (see
    /// [`Context::site`]).
    pub fn initialized(&self, params: InitializedParams, ctx: &Context) {
        let mut unread = ctx.unread.lock().unwrap_or_else(PoisonError::into_inner);
        *unread = params.unread;
        drop(unread);
        let mut session = ctx.session.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(site) = params.site {
            session.site = Arc::new(site);
        }
        session.output_prefix = params.output_prefix;
        session.drawn = Arc::new(params.drawn);
    }

    /// The answer to `initialize`.
    pub fn initialize_result(&self, setup: &Setup) -> InitializeResult {
        InitializeResult {
            protocol_version: PROTOCOL_VERSION.into(),
            plugin: self.info(),
            capabilities: self.capabilities_for(setup),
            config_files: setup.config_files.clone(),
        }
    }

    /// Parses a file. Fails if the plugin has no parser.
    pub async fn parse(&self, params: ParseParams, ctx: &Context) -> PluginResult<ParseResult> {
        self.parser
            .as_ref()
            .ok_or_else(|| missing("parser"))?
            .parse(params, ctx)
            .await
    }

    /// Renders a document, once the nodes that plugins draw in the
    /// format's markup are drawn. Fails if the plugin has no renderer.
    pub async fn render(
        &self,
        mut params: RenderParams,
        ctx: &Context,
    ) -> PluginResult<RenderResult> {
        let renderer = self.renderer.as_ref().ok_or_else(|| missing("renderer"))?;
        let mut ctx = ctx.working(&renderer.reads(), &params.format, true);
        let drawn = ctx.drawn(&params.format.markup);
        if drawn.is_empty() {
            return renderer.render(params, &ctx).await;
        }
        let drawing = draw::replace(
            &mut params.document.children,
            &params.document.source,
            &drawn,
            renderer.draws_itself(&ctx),
            &params.format,
            &ctx,
        )
        .await?;
        ctx.drawn_files = drawing.files.into();
        let mut result = renderer.render(params, &ctx).await?;
        result.diagnostics.splice(0..0, drawing.diagnostics);
        result.dependencies.extend(drawing.dependencies);
        Ok(result)
    }

    /// Draws nodes of the kinds the plugin draws (see [`Plugin::draw`]).
    pub async fn draw_nodes(&self, params: DrawParams, ctx: &Context) -> PluginResult<DrawResult> {
        let ctx = ctx.working(&[], &params.format, true);
        draw::answer(&self.draws, params, &ctx).await
    }
}

pub(crate) fn missing(part: &str) -> PluginError {
    PluginError::new(format!("this plugin has no {part}"))
}

// ---------------------------------------------------------------------------
// Context
// ---------------------------------------------------------------------------

/// Something a plugin reports to the host outside of a result.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A log line.
    Log(LogParams),
    /// Progress on long-running work.
    Progress(ProgressParams),
    /// Diagnostics.
    Diagnostics(DiagnosticsParams),
}

/// Where a [`Context`] sends [`Event`]s and requests to the host: the RPC
/// connection, or the host directly for in-process plugins.
pub trait EventSink: Send + Sync + 'static {
    /// Delivers one event.
    fn send(&self, event: Event) -> BoxFuture<'_, ()>;

    /// Asks the host to parse text with another parser (`host/parse`).
    /// The default says it cannot.
    fn parse(&self, params: HostParseParams) -> BoxFuture<'_, Result<ParseResult, String>> {
        let _ = params;
        Box::pin(async { Err("parsing through the host is not available here".to_owned()) })
    }

    /// Asks the host for what stands for nodes that plugins draw
    /// (`host/render`). The default says it cannot.
    fn render(&self, params: HostRenderParams) -> BoxFuture<'_, Result<DrawResult, String>> {
        let _ = params;
        Box::pin(async { Err("drawing through the host is not available here".to_owned()) })
    }
}

/// The parts of a session `initialized` may change.
#[derive(Debug)]
struct Session {
    site: Arc<SiteInfo>,
    output_prefix: Option<String>,
    /// By markup, the kinds that plugins draw.
    drawn: Arc<BTreeMap<String, Vec<String>>>,
}

/// What a plugin operation can see and do besides its params: the project
/// and site, the plugin's options, and reporting to the host.
#[derive(Clone)]
pub struct Context {
    events: Arc<dyn EventSink>,
    /// The site and output prefix: from `initialize`, then from
    /// `initialized`.
    session: Arc<RwLock<Session>>,
    /// What `initialize` started the session with.
    setup: Arc<Setup>,
    collections: Arc<Collections>,
    /// The collections the running hook (or the renderer) declares it
    /// reads.
    reads: Arc<[String]>,
    /// The format of the request.
    format: Arc<FormatInfo>,
    /// Whether what runs may ask for the format.
    reads_format: bool,
    /// The files that what plugins drew on the page names.
    drawn_files: Arc<[FileEntry]>,
    /// The plugin's collections no configured plugin reads.
    unread: Arc<Mutex<Vec<String>>>,
    stash: Arc<Stash>,
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("project", self.project())
            .field("site", &self.site())
            .field("settings", self.settings())
            .finish_non_exhaustive()
    }
}

impl Context {
    /// A context for the session started by `initialize`.
    pub fn new(events: Arc<dyn EventSink>, setup: &Setup) -> Self {
        Self {
            events,
            session: Arc::new(RwLock::new(Session {
                site: Arc::new(setup.params.site.clone()),
                output_prefix: None,
                drawn: Arc::default(),
            })),
            setup: Arc::new(setup.clone()),
            collections: Arc::default(),
            reads: Arc::new([]),
            format: Arc::default(),
            reads_format: false,
            drawn_files: Arc::new([]),
            unread: Arc::default(),
            stash: Arc::new(Stash {
                dir: (!setup.params.stash.is_empty()).then(|| PathBuf::from(&setup.params.stash)),
            }),
        }
    }

    /// This context for a request for `format` that reads `reads`: it may
    /// read the collections they name, and the format if they do or
    /// `reads_format` says so.
    fn working(&self, reads: &[Data], format: &FormatInfo, reads_format: bool) -> Self {
        Self {
            reads: hooks::collections_read(reads).into(),
            reads_format: reads_format || reads.iter().any(|d| matches!(d, Data::Format(_))),
            format: if *self.format == *format {
                Arc::clone(&self.format)
            } else {
                Arc::new(format.clone())
            },
            drawn_files: Arc::new([]),
            ..self.clone()
        }
    }

    /// The format the request is for. A hook has it only if it declares
    /// [`Hook::reads_format`], as its result may otherwise be used for
    /// other formats; a renderer and a [`draw::Draw`] always have it.
    pub fn format(&self) -> PluginResult<&FormatInfo> {
        if self.reads_format {
            Ok(&self.format)
        } else {
            Err(PluginError::new(
                "the hook does not declare that it reads the format (`Hook::reads_format`, or \
                 `FORMAT` in its `reads`)",
            ))
        }
    }

    /// For a renderer: the files that what plugins drew on this page names
    /// by their paths (see [`draw::Drawing::file`]).
    pub fn drawn_files(&self) -> &[FileEntry] {
        &self.drawn_files
    }

    /// The kinds that plugins draw in `markup`.
    fn drawn(&self, markup: &str) -> Vec<String> {
        self.session
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .drawn
            .get(markup)
            .cloned()
            .unwrap_or_default()
    }

    /// Sends a `host/render` request. The SDK does it for a renderer
    /// before [`Renderer::render`].
    pub(crate) async fn host_render(&self, params: HostRenderParams) -> PluginResult<DrawResult> {
        self.events.render(params).await.map_err(PluginError::new)
    }

    /// The entries of a collection the running hook (or the renderer)
    /// declares in its reads ([`Hook::reads`]), in the host's order, each
    /// with the plugin that wrote it and the document it was written for.
    /// They are decoded once per type and kept. Fails if the hook does not
    /// declare the collection, if it has not been delivered, or if an
    /// entry does not decode as `T`.
    pub fn entries<T: DeserializeOwned + Send + Sync + 'static>(
        &self,
        c: &Collection<T>,
    ) -> PluginResult<Arc<Vec<EntryOf<T>>>> {
        self.check_reads(c.name())?;
        self.collections.read(&self.format.name, c)
    }

    /// [`Context::entries`] for a collection known only by name: the
    /// delivered entries as they are, without decoding.
    pub fn entries_value(&self, name: &str) -> PluginResult<Arc<Vec<Entry>>> {
        self.check_reads(name)?;
        self.collections
            .raw(&self.format.name, name)
            .ok_or_else(|| {
                PluginError::new(format!("the collection `{name}` has not been delivered"))
            })
    }

    fn check_reads(&self, name: &str) -> PluginResult<()> {
        if self.reads.iter().any(|r| r == name) {
            Ok(())
        } else {
            Err(PluginError::new(format!(
                "the collection `{name}` is not declared in the hook's reads (see `Hook::reads`)"
            )))
        }
    }

    /// Whether no configured plugin reads the collection `c`, which this
    /// plugin writes: the host drops its entries, so the work can be
    /// skipped. Known after `initialized`; false before.
    pub fn is_unread<T>(&self, c: &Collection<T>) -> bool {
        self.is_unread_name(c.name())
    }

    /// [`Context::is_unread`] for a collection known only by name.
    pub fn is_unread_name(&self, name: &str) -> bool {
        self.unread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|n| n == name)
    }

    /// The plugin's stash: its directory for files it makes during the
    /// build.
    pub fn stash(&self) -> &Stash {
        &self.stash
    }

    /// The project being built: its directory, source directory and files.
    pub fn project(&self) -> &ProjectInfo {
        &self.setup.params.project
    }

    /// The site the project renders to: its title and base URL. Once
    /// `initialized` came with a site (a plugin declared an output
    /// prefix), that one: its base URL ends in the whole prefix.
    pub fn site(&self) -> Arc<SiteInfo> {
        Arc::clone(
            &self
                .session
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .site,
        )
    }

    /// The whole output prefix (every plugin's, joined in config order),
    /// once `initialized` came with one.
    pub fn output_prefix(&self) -> Option<String> {
        self.session
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .output_prefix
            .clone()
    }

    /// Where the plugin's settings are: the project's `.config/` directory
    /// and the plugin's name in the project config.
    pub fn config(&self) -> &ConfigInfo {
        &self.setup.params.config
    }

    /// The plugin's settings, as its loader read them (null if none; see
    /// [`Plugin::settings`]).
    pub fn settings(&self) -> &Value {
        &self.setup.settings
    }

    /// Parses `text` with the project's parser for files with `extension`
    /// (`"md"`, `"rst"`, ...), as part of the document `source`: e.g. a doc
    /// comment. The parser gets the declared syntax; the result is not
    /// normalized (no generated ids or link targets). See
    /// [`Context::host_parse`] to name the parser or parse a fragment.
    pub async fn parse(
        &self,
        extension: impl Into<String>,
        source: impl Into<String>,
        text: impl Into<String>,
    ) -> PluginResult<ParseResult> {
        self.host_parse(HostParseParams {
            extension: extension.into(),
            source: source.into(),
            text: text.into(),
            ..HostParseParams::default()
        })
        .await
    }

    /// Sends a `host/parse` request: [`Context::parse`] with every field,
    /// such as the parser's name, a fragment context and the text's origin.
    /// Parsers may call it while parsing (an included file in another
    /// markup); one that does guards against include cycles itself.
    pub async fn host_parse(&self, params: HostParseParams) -> PluginResult<ParseResult> {
        self.events.parse(params).await.map_err(PluginError::new)
    }

    /// Sends a log line to the host.
    pub async fn log(&self, level: LogLevel, message: impl Into<String>) {
        self.events
            .send(Event::Log(LogParams {
                level,
                message: message.into(),
            }))
            .await;
    }

    /// Logs at debug level.
    pub async fn debug(&self, message: impl Into<String>) {
        self.log(LogLevel::Debug, message).await;
    }

    /// Logs at info level.
    pub async fn info(&self, message: impl Into<String>) {
        self.log(LogLevel::Info, message).await;
    }

    /// Logs at warning level.
    pub async fn warn(&self, message: impl Into<String>) {
        self.log(LogLevel::Warn, message).await;
    }

    /// Reports progress.
    pub async fn progress(&self, message: impl Into<String>, percentage: Option<u8>) {
        self.events
            .send(Event::Progress(ProgressParams {
                message: message.into(),
                percentage,
            }))
            .await;
    }

    /// Reports a diagnostic outside of any result.
    pub async fn diagnostic(&self, diagnostic: Diagnostic) {
        self.events
            .send(Event::Diagnostics(DiagnosticsParams {
                diagnostics: vec![diagnostic],
            }))
            .await;
    }
}

/// Writes `bytes` to `path`, creating its directories, so that nobody reads
/// a part of them. A file with that content already is not touched: it may
/// be read at the same time, which Windows can refuse while it is replaced.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // One at a time: of two that write the same file, the second finds it.
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    match std::fs::metadata(path) {
        Ok(old) => {
            let same_size = old.len() == bytes.len() as u64;
            if same_size && std::fs::read(path).is_ok_and(|old| old == bytes) {
                return Ok(());
            }
        }
        // Nobody reads a new file before this returns, and a temporary one
        // would take twice the time.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            return std::fs::write(path, bytes);
        }
        Err(e) => return Err(e),
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = path.with_file_name(name);
    let result = std::fs::write(&temporary, bytes).and_then(|()| {
        // Windows refuses to replace a file while some programs read it.
        let mut tries = 0;
        loop {
            match std::fs::rename(&temporary, path) {
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                done => return done,
            }
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A plugin's stash: a directory of its own for files it makes during the
/// build, kept between builds. Files in it reach other plugins as
/// [`shape::File`] values, through collections (the host's
/// [`FILES`] collection copies them to the output).
#[derive(Debug, Clone, Default)]
pub struct Stash {
    dir: Option<PathBuf>,
}

impl Stash {
    /// A stash in `dir` (the host gives a plugin its stash in
    /// `initialize`; this is for tests and in-process hosts).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
        }
    }

    /// The stash directory, if the session has one.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Writes `bytes` to `path` in the stash, creating its directories,
    /// and returns the [`shape::File`] naming it. `path` is relative, with
    /// `/` separators, and may not leave the stash.
    ///
    /// The stash is the same for all the formats of a build, which may run
    /// at once, and is kept for the next one: a file whose content depends
    /// on the format needs a name of its own, such as one with a digest of
    /// its content.
    pub fn write(&self, path: &str, bytes: &[u8]) -> PluginResult<shape::File> {
        let dir = self
            .dir
            .as_ref()
            .ok_or_else(|| PluginError::new("this session has no stash directory"))?;
        let relative = Path::new(path);
        let safe = !path.is_empty()
            && !path.contains('\\')
            && relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        if !safe {
            return Err(PluginError::new(format!(
                "`{path}` is not a relative path inside the stash"
            )));
        }
        let full = dir.join(relative);
        write_whole(&full, bytes)?;
        Ok(shape::File(FileContent::Stash(path.to_owned())))
    }

    /// The content of `file`: its bytes, or the stash file it names. A
    /// path from another plugin's entry is absolute (the host makes it so);
    /// a relative one is in this stash.
    pub fn read(&self, file: &shape::File) -> PluginResult<Vec<u8>> {
        match &file.0 {
            FileContent::Bytes(bytes) => Ok(bytes.clone()),
            FileContent::Stash(path) => {
                let path = Path::new(path);
                let full = if path.is_absolute() {
                    path.to_owned()
                } else {
                    self.dir
                        .as_ref()
                        .ok_or_else(|| PluginError::new("this session has no stash directory"))?
                        .join(path)
                };
                Ok(std::fs::read(full)?)
            }
        }
    }
}

/// Sends events to the host as notifications.
struct PeerSink(Peer);

impl EventSink for PeerSink {
    fn send(&self, event: Event) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            // If the connection is gone there is no one left to tell.
            let _ = match event {
                Event::Log(p) => self.0.notify::<notification::Log>(&p).await,
                Event::Progress(p) => self.0.notify::<notification::Progress>(&p).await,
                Event::Diagnostics(p) => self.0.notify::<notification::Diagnostics>(&p).await,
            };
        })
    }

    fn parse(&self, params: HostParseParams) -> BoxFuture<'_, Result<ParseResult, String>> {
        Box::pin(async move {
            self.0
                .request::<request::HostParse>(&params)
                .await
                .map_err(|e| e.to_string())
        })
    }

    fn render(&self, params: HostRenderParams) -> BoxFuture<'_, Result<DrawResult, String>> {
        Box::pin(async move {
            self.0
                .request::<request::HostRender>(&params)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A relative URL from the document `from` to the file `to`, both given
/// relative to the source directory with `/` separators: e.g. from
/// `guide/a.md` to `index.md` is `../index.md`.
pub fn relative_path(from: &str, to: &str) -> String {
    let from_parts: Vec<&str> = from.split('/').collect();
    let from_dir = &from_parts[..from_parts.len() - 1];
    let to_parts: Vec<&str> = to.split('/').collect();
    let common = from_dir
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out = "../".repeat(from_dir.len() - common);
    out.push_str(&to_parts[common..].join("/"));
    out
}

// ---------------------------------------------------------------------------
// Testing
// ---------------------------------------------------------------------------

/// Helpers for testing plugins without a host.
pub mod testing {
    use super::*;
    use lsdocs_protocol::doctree::Document;

    struct Discard;

    impl EventSink for Discard {
        fn send(&self, _event: Event) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    /// What [`command_over_pipe`] got back: the command's exit code and the
    /// program's output.
    #[derive(Debug)]
    pub struct CommandRun {
        /// The exit code the `command` request returned.
        pub exit_code: i32,
        /// The program's exit status and what it wrote to stdout and stderr.
        pub output: std::process::Output,
    }

    /// Runs one command in a plugin program as the host does: starts
    /// `program` with `LSDOCS_PIPE` set (stdin null, stdout and stderr
    /// captured), then sends `initialize`, `initialized`, `command` and
    /// `shutdown`/`exit` over the pipe. Fails at once, with the program's
    /// stderr, if it exits without connecting; times out after 60 seconds.
    pub fn command_over_pipe(
        mut program: std::process::Command,
        params: CommandParams,
    ) -> Result<CommandRun, String> {
        use std::process::Stdio;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async move {
            let name = pipe::unique_name();
            let listener =
                pipe::Listener::bind(&name).map_err(|e| format!("cannot listen: {e}"))?;
            let child = program
                .env(pipe::ENV_VAR, &name)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("cannot start the program: {e}"))?;
            // Collect the output as it comes, so a full pipe cannot stall
            // the program.
            let mut waited = tokio::task::spawn_blocking(move || child.wait_with_output());
            let session = async {
                let mut accepting = Box::pin(listener.accept());
                // The connection, or the program's output if it exits first.
                let connected = std::future::poll_fn(|cx| {
                    use std::task::Poll;
                    if let Poll::Ready(accepted) = accepting.as_mut().poll(cx) {
                        return Poll::Ready(Ok(accepted));
                    }
                    if let Poll::Ready(output) = Pin::new(&mut waited).poll(cx) {
                        return Poll::Ready(Err(output));
                    }
                    Poll::Pending
                })
                .await;
                let transport = match connected {
                    Ok(accepted) => {
                        accepted.map_err(|e| format!("the program did not connect: {e}"))?
                    }
                    Err(Ok(Ok(output))) => {
                        return Err(format!(
                            "the program exited ({}) without connecting: {}",
                            output.status,
                            String::from_utf8_lossy(&output.stderr).trim_end()
                        ));
                    }
                    Err(_) => return Err("waiting for the program failed".to_owned()),
                };
                let (host, connection) =
                    lsdocs_rpc::connect(transport, Router::new(), Options::default());
                let running = tokio::spawn(connection.run());
                let failed = |e: lsdocs_rpc::Error| e.to_string();
                host.request::<request::Initialize>(&InitializeParams::default())
                    .await
                    .map_err(failed)?;
                host.notify::<notification::Initialized>(&InitializedParams::default())
                    .await
                    .map_err(failed)?;
                let result = host
                    .request::<request::Command>(&params)
                    .await
                    .map_err(failed)?;
                host.request::<request::Shutdown>(&())
                    .await
                    .map_err(failed)?;
                host.notify::<notification::Exit>(&())
                    .await
                    .map_err(failed)?;
                let _ = running.await;
                Ok::<_, String>(result.exit_code)
            };
            let exit_code = tokio::time::timeout(std::time::Duration::from_secs(60), session)
                .await
                .map_err(|_| "the command timed out".to_owned())??;
            let output = waited
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(CommandRun { exit_code, output })
        })
    }

    /// A context for `initialize` whose events (logs, progress, notified
    /// diagnostics) are dropped.
    pub fn context(setup: &Setup) -> Context {
        Context::new(Arc::new(Discard), setup)
    }

    /// [`context`] for a build of `format`: [`run`] runs the hooks for it.
    pub fn context_for(setup: &Setup, format: FormatInfo) -> Context {
        Context {
            format: Arc::new(format),
            ..context(setup)
        }
    }

    /// Answers `host/render` with the given plugins; events are dropped.
    struct WithDrawers {
        /// Each with a context of its own.
        plugins: Vec<(Plugin, Context)>,
    }

    impl EventSink for WithDrawers {
        fn send(&self, _event: Event) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn render(&self, params: HostRenderParams) -> BoxFuture<'_, Result<DrawResult, String>> {
            Box::pin(async move {
                let markup = params.format.markup.clone();
                let drawer = |kind: &str| {
                    self.plugins.iter().position(|(p, ctx)| {
                        draws(p, &ctx.setup)
                            .any(|(name, markups)| name == kind && markups.contains(&markup))
                    })
                };
                draw::in_rounds(params, drawer, |i, params| async move {
                    let (plugin, ctx) = &self.plugins[i];
                    plugin
                        .draw_nodes(params, ctx)
                        .await
                        .map_err(|e| e.to_string())
                })
                .await
            })
        }
    }

    /// The kinds `plugin` draws, each with its markups.
    fn draws(plugin: &Plugin, setup: &Setup) -> impl Iterator<Item = (String, Vec<String>)> {
        plugin
            .defines_for(setup)
            .nodes
            .into_iter()
            .map(|n| (n.name, n.draws))
    }

    /// A context for `initialize` for testing the renderer `plugin` with
    /// what `others` draw, as the host would have them draw it. Each of
    /// them gets the same params, without the settings.
    #[allow(clippy::panic)]
    pub fn context_with_plugins(plugin: &Plugin, setup: &Setup, others: Vec<Plugin>) -> Context {
        let others: Vec<(Plugin, Context)> = others
            .into_iter()
            .map(|other| {
                let setup = Setup::with_settings(setup.params.clone(), Value::Null);
                other
                    .check_draws(&setup)
                    .unwrap_or_else(|e| panic!("{}: {e}", other.name));
                let ctx = context(&setup);
                (other, ctx)
            })
            .collect();
        let mut drawn: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (other, ctx) in &others {
            for (kind, markups) in draws(other, &ctx.setup) {
                for markup in markups {
                    drawn.entry(markup).or_default().push(kind.clone());
                }
            }
        }
        let ctx = Context::new(Arc::new(WithDrawers { plugins: others }), setup);
        plugin.initialized(
            InitializedParams {
                drawn,
                ..InitializedParams::default()
            },
            &ctx,
        );
        ctx
    }

    /// The setup `plugin` gets for `params`: its loader reads its settings
    /// from `params.config`. Panics if they cannot be read.
    #[allow(clippy::panic)]
    pub fn setup(plugin: &Plugin, params: InitializeParams) -> Setup {
        plugin
            .setup(&params)
            .unwrap_or_else(|e| panic!("cannot read the settings: {e}"))
    }

    /// Answers `host/parse` with the given parser plugins, as the host
    /// would (`parser` names a plugin by its program name, not its config
    /// name); events are dropped, and the parsers cannot send `host/parse`
    /// themselves.
    struct WithParsers {
        parsers: Vec<Plugin>,
        syntax: Syntax,
        setup: Setup,
    }

    impl EventSink for WithParsers {
        fn send(&self, _event: Event) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn parse(&self, params: HostParseParams) -> BoxFuture<'_, Result<ParseResult, String>> {
            Box::pin(async move {
                let takes = |p: &Plugin| {
                    p.capabilities().parse.is_some_and(|cap| {
                        cap.extensions
                            .iter()
                            .any(|e| e.eq_ignore_ascii_case(&params.extension))
                    })
                };
                let parser =
                    match &params.parser {
                        Some(name) => {
                            let parser = self
                                .parsers
                                .iter()
                                .find(|p| p.info().name == *name)
                                .ok_or_else(|| format!("no parser named `{name}`"))?;
                            if !takes(parser) {
                                return Err(format!(
                                    "the parser `{name}` does not take `.{}` files",
                                    params.extension
                                ));
                            }
                            parser
                        }
                        None => self.parsers.iter().find(|p| takes(p)).ok_or_else(|| {
                            format!("no parser takes `.{}` files", params.extension)
                        })?,
                    };
                let ctx = context(&self.setup);
                parser
                    .parse(
                        ParseParams {
                            source: params.source,
                            text: params.text,
                            syntax: self.syntax.clone(),
                            fragment: params.fragment,
                            origin: params.origin,
                        },
                        &ctx,
                    )
                    .await
                    .map_err(|e| e.to_string())
            })
        }
    }

    /// A context for `initialize` whose `host/parse` requests go to
    /// `parsers` (the first taking the extension), with the syntax that
    /// `plugin` and the parsers declare, as the host would give them.
    pub fn context_with_parsers(plugin: &Plugin, setup: &Setup, parsers: Vec<Plugin>) -> Context {
        let mut syntax = Syntax::default();
        for defines in std::iter::once(plugin)
            .chain(&parsers)
            .map(|p| p.capabilities_for(setup).defines)
        {
            add_definitions(&mut syntax, defines);
        }
        let sink = WithParsers {
            parsers,
            syntax,
            setup: setup.clone(),
        };
        Context::new(Arc::new(sink), setup)
    }

    /// Adds what `defines` declares to `syntax`: an override replaces the
    /// definition of the same name, otherwise the first one stays. (The
    /// host refuses to start on two definitions of one name when neither
    /// is an override; here the first wins instead.)
    fn add_definitions(syntax: &mut Syntax, defines: Defines) {
        for d in defines.directives {
            match syntax
                .directives
                .iter_mut()
                .find(|x| x.name == d.syntax.name)
            {
                Some(existing) if d.is_override => *existing = d.syntax,
                Some(_) => {}
                None => syntax.directives.push(d.syntax),
            }
        }
        for r in defines.roles {
            match syntax.roles.iter_mut().find(|x| x.name == r.syntax.name) {
                Some(existing) if r.is_override => *existing = r.syntax,
                Some(_) => {}
                None => syntax.roles.push(r.syntax),
            }
        }
    }

    /// Runs `plugin`'s hooks alone over `documents`, one hook at a time in
    /// stage order, then in the order they were declared: a document hook
    /// on each document containing a node kind, directive or role it
    /// reads (or on every document if it reads none), a project hook once,
    /// and every collection they write delivered back to the plugin, with
    /// its entries so far, when a writer is done (collections nobody
    /// writes are delivered empty). Documents generated by project hooks
    /// join the set. Hooks in
    /// [`Stage::Index`](lsdocs_protocol::Stage::Index) and
    /// [`Stage::Audit`](lsdocs_protocol::Stage::Audit) are skipped
    /// (they run after render). The session's setup is the one for
    /// default `initialize` params; see [`run_hooks_in`] and [`run`] for
    /// more.
    ///
    /// This is simpler than the host's build graph, so a test passing here
    /// does not prove the declarations right:
    ///
    /// - hooks run in (stage, priority) order, a plugin's hooks of equal
    ///   priority in their declared order; there are no other plugins, so
    ///   collection reads are not checked against writers;
    /// - generated documents go through every later document hook, not
    ///   only the hooks their generator precedes;
    /// - entries are not checked against shapes or reduced to readers'
    ///   shapes, and stash paths are not made absolute.
    pub async fn run_hooks(
        plugin: &Plugin,
        documents: Vec<Document>,
    ) -> PluginResult<Vec<Document>> {
        let setup = plugin
            .setup(&InitializeParams::default())
            .map_err(PluginError::new)?;
        let run = run(plugin, &context(&setup), documents).await?;
        Ok(run
            .documents
            .into_iter()
            .map(|(document, _)| document)
            .collect())
    }

    /// [`run_hooks`] with the context `ctx` (e.g. from [`context`] or
    /// [`context_with_parsers`]). Returns each document with the
    /// diagnostics its document hooks reported (project hooks' are
    /// dropped; see [`run`] for them and for the entries).
    pub async fn run_hooks_in(
        plugin: &Plugin,
        ctx: &Context,
        documents: Vec<Document>,
    ) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
        Ok(run(plugin, ctx, documents).await?.documents)
    }

    /// What [`run`] produced.
    #[derive(Debug, Default)]
    pub struct TestRun {
        /// Each document with the diagnostics its document hooks reported.
        pub documents: Vec<(Document, Vec<Diagnostic>)>,
        /// The diagnostics project hooks reported.
        pub project_diagnostics: Vec<Diagnostic>,
        collections: std::collections::BTreeMap<String, Vec<Entry>>,
    }

    impl TestRun {
        /// The entries the hooks wrote to the collection `name`, stamped as
        /// the host would (`from`, the plugin's name; `source`, the
        /// document of a document hook).
        pub fn entries(&self, name: &str) -> Vec<Entry> {
            self.collections.get(name).cloned().unwrap_or_default()
        }

        /// Every collection the hooks wrote to, by name, with its entries.
        pub fn collections(&self) -> &std::collections::BTreeMap<String, Vec<Entry>> {
            &self.collections
        }

        /// The documents alone.
        pub fn into_documents(self) -> Vec<Document> {
            self.documents.into_iter().map(|(d, _)| d).collect()
        }
    }

    /// [`run_hooks_in`], answering with everything the hooks produced.
    pub async fn run(
        plugin: &Plugin,
        ctx: &Context,
        documents: Vec<Document>,
    ) -> PluginResult<TestRun> {
        use lsdocs_protocol::{Scope, Stage, kind_matches};
        let from = plugin.info().name;
        let mut out = TestRun {
            documents: documents.into_iter().map(|d| (d, Vec::new())).collect(),
            ..TestRun::default()
        };
        // Stage, then priority, as the host orders hooks; the sort is
        // stable, so declaration order decides a tie.
        let mut decls = plugin.hook_decls(&ctx.setup);
        let format = &*ctx.format;
        decls.retain(|d| d.runs_for(&format.name));
        decls.sort_by_key(|d| (d.stage, d.priority));
        // Collections nobody writes are delivered empty, as the host does.
        let written: Vec<String> = decls
            .iter()
            .flat_map(|d| hooks::collections_read(&d.writes))
            .collect();
        for decl in &decls {
            for name in hooks::collections_read(&decl.reads) {
                if !written.contains(&name) {
                    let params = CollectionParams {
                        name,
                        entries: vec![],
                        format: format.clone(),
                    };
                    plugin.collection(params, ctx).await?;
                }
            }
        }
        for decl in decls {
            if matches!(decl.stage, Stage::Index | Stage::Audit) {
                continue;
            }
            let writes = hooks::collections_read(&decl.writes);
            match decl.scope {
                Scope::Document => {
                    let kinds = decl.node_filter();
                    for (document, diagnostics) in &mut out.documents {
                        if !kinds.is_empty()
                            && !document
                                .descendants()
                                .any(|n| kinds.iter().any(|k| kind_matches(k, &n.kind())))
                        {
                            continue;
                        }
                        let source = document.source.clone();
                        let result = plugin
                            .hook_document(
                                HookDocumentParams {
                                    hook: decl.id.clone(),
                                    document: document.clone(),
                                    format: format.clone(),
                                },
                                ctx,
                            )
                            .await?;
                        if let Some(changed) = result.document {
                            *document = changed;
                        }
                        for (key, value) in result.metadata.into_iter().flatten() {
                            if value.is_null() {
                                document.metadata.remove(&key);
                            } else {
                                document.metadata.insert(key, value);
                            }
                        }
                        stamp(&mut out.collections, &from, Some(&source), result.entries);
                        diagnostics.extend(result.diagnostics);
                    }
                }
                Scope::Project => {
                    let result = plugin
                        .hook_project(
                            HookProjectParams {
                                hook: decl.id,
                                format: format.clone(),
                            },
                            ctx,
                        )
                        .await?;
                    stamp(&mut out.collections, &from, None, result.entries);
                    out.project_diagnostics.extend(result.diagnostics);
                    out.documents
                        .extend(result.documents.into_iter().map(|d| (d, Vec::new())));
                }
            }
            for name in writes {
                let entries = out.collections.get(&name).cloned().unwrap_or_default();
                plugin
                    .collection(
                        CollectionParams {
                            name,
                            entries,
                            format: format.clone(),
                        },
                        ctx,
                    )
                    .await?;
            }
        }
        Ok(out)
    }

    fn stamp(
        collections: &mut std::collections::BTreeMap<String, Vec<Entry>>,
        from: &str,
        source: Option<&str>,
        entries: lsdocs_protocol::Entries,
    ) {
        for (name, values) in entries {
            collections
                .entry(name)
                .or_default()
                .extend(values.into_iter().map(|value| Entry {
                    from: from.to_owned(),
                    source: source.map(str::to_owned),
                    value,
                }));
        }
    }
}

// ---------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------

/// The body of a plugin program's `main`: the command line every SDK
/// plugin takes, from the process's arguments. `run-plugin` (or no
/// arguments) serves the plugin until the host is done with it;
/// `<command> [args...]` runs one of its commands standalone (no project,
/// default settings); `--version` prints its version and the protocol
/// version; `--help` lists these and its commands. See [`main_with`].
pub fn main(plugin: Plugin) -> ExitCode {
    main_with(plugin, std::env::args_os().skip(1).collect())
}

/// Serves `plugin` on a runtime of its own until the host is done with it,
/// then returns an exit code.
pub(crate) fn serve_blocking(plugin: Plugin) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{}: failed to start: {e}", plugin.name);
            return 1;
        }
    };
    let name = plugin.name.clone();
    match runtime.block_on(serve(plugin)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{name}: {e}");
            1
        }
    }
}

/// Serves `plugin` over the pipe named in `LSDOCS_PIPE` if set, otherwise
/// over stdio. Must run inside a tokio runtime.
pub async fn serve(plugin: Plugin) -> Result<(), lsdocs_rpc::Error> {
    let transport = if std::env::var_os(pipe::ENV_VAR).is_some() {
        pipe::connect_from_env().await
    } else {
        transport::stdio()
    }
    .map_err(lsdocs_rpc::Error::Io)?;
    serve_on(plugin, transport).await
}

/// Serves `plugin` over a given transport until the host sends `exit` or
/// closes the connection.
pub async fn serve_on(plugin: Plugin, transport: Transport) -> Result<(), lsdocs_rpc::Error> {
    let options = Options {
        max_concurrency: plugin.max_concurrency.map(|n| n as usize),
        ..Options::default()
    };
    let (_peer, connection) = lsdocs_rpc::connect(transport, router(Arc::new(plugin)), options);
    connection.run().await
}

fn not_initialized() -> RpcError {
    RpcError::new(
        ErrorCode::INVALID_REQUEST,
        "`initialize` has not been called",
    )
}

fn plugin_error(e: PluginError) -> RpcError {
    RpcError::internal(e.message)
}

/// Routes protocol requests to `plugin`. Phase requests are only routed for
/// the parts the plugin has, so others are answered with "method not
/// found".
fn router(plugin: Arc<Plugin>) -> Router {
    let session: Arc<OnceLock<Context>> = Arc::new(OnceLock::new());

    let init_session = session.clone();
    let init_plugin = plugin.clone();
    let mut router = Router::new()
        .request::<request::Initialize, _, _>(move |params, peer| {
            let result = match init_plugin.setup(&params) {
                Err(message) => Err(RpcError::internal(message)),
                Ok(setup) => {
                    if init_session
                        .set(Context::new(Arc::new(PeerSink(peer)), &setup))
                        .is_ok()
                    {
                        Ok(init_plugin.initialize_result(&setup))
                    } else {
                        Err(RpcError::new(
                            ErrorCode::INVALID_REQUEST,
                            "already initialized",
                        ))
                    }
                }
            };
            async move { result }
        })
        .notification::<notification::Initialized, _>({
            let session = session.clone();
            let plugin = plugin.clone();
            move |params, _| {
                if let Some(ctx) = session.get() {
                    plugin.initialized(params, ctx);
                }
            }
        })
        .request::<request::Shutdown, _, _>({
            let session = session.clone();
            let plugin = plugin.clone();
            move |(), _| {
                if let Some(ctx) = session.get() {
                    plugin.shutdown(ctx);
                }
                async { Ok(()) }
            }
        })
        .notification::<notification::Exit, _>(|(), peer| peer.close());

    // Each phase handler: look up the session, then call the plugin.
    macro_rules! route {
        ($req:ty, $method:ident) => {{
            let plugin = plugin.clone();
            let session = session.clone();
            router = router.request::<$req, _, _>(move |params, _| {
                let plugin = plugin.clone();
                let ctx = session.get().cloned();
                async move {
                    let ctx = ctx.ok_or_else(not_initialized)?;
                    plugin.$method(params, &ctx).await.map_err(plugin_error)
                }
            });
        }};
    }

    if plugin.parser.is_some() {
        route!(request::Parse, parse);
    }
    if !plugin.hooks.is_empty() {
        route!(request::HookDocument, hook_document);
        route!(request::HookProject, hook_project);
    }
    if !plugin.hooks.is_empty() || plugin.renderer.is_some() {
        route!(request::Collection, collection);
    }
    if plugin.renderer.is_some() {
        route!(request::Render, render);
    }
    if !plugin.draws.is_empty() {
        route!(request::Draw, draw_nodes);
        // The plugin may be rendering, waiting for what it draws itself.
        router = router.nested::<request::Draw>();
    }
    if !plugin.commands.is_empty() {
        let plugin = plugin.clone();
        let session = session.clone();
        router = router.request::<request::Command, _, _>(move |params, _| {
            let plugin = plugin.clone();
            let ctx = session.get().cloned();
            async move {
                let ctx = ctx.ok_or_else(not_initialized)?;
                // The handler may block on stdin or run long: off the
                // connection's thread.
                tokio::task::spawn_blocking(move || plugin.run_command(params, &ctx))
                    .await
                    .map_err(|e| RpcError::internal(format!("the command failed: {e}")))?
                    .map_err(|e| RpcError::new(ErrorCode::INVALID_PARAMS, e))
            }
        });
    }
    router
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use lsdocs_protocol::doctree::{Document, text};
    use lsdocs_protocol::{Data, HookDecl, InitializedParams, Scope, Stage};
    use lsdocs_rpc::Error;
    use std::sync::Mutex;

    #[test]
    fn relative_paths() {
        assert_eq!(relative_path("index.md", "guide/a.md"), "guide/a.md");
        assert_eq!(relative_path("guide/a.md", "index.md"), "../index.md");
        assert_eq!(relative_path("guide/a.md", "guide/b.md"), "b.md");
        assert_eq!(relative_path("guide/x/a.md", "ref/b.md"), "../../ref/b.md");
        assert_eq!(relative_path("a.md", "a.md"), "a.md");
    }

    /// Upper-cases the document's top-level text, logging the site title.
    struct Upper;

    impl RewriteDocument for Upper {
        async fn run(
            &self,
            doc: &mut Document,
            _out: &mut DocumentOutput<Rewrite>,
            ctx: &Context,
        ) -> PluginResult<()> {
            ctx.info(format!("site is {:?}", ctx.site().title)).await;
            for node in &mut doc.children {
                if let doctree::Node::Text(t) = node {
                    t.value = t.value.to_uppercase();
                }
            }
            Ok(())
        }
    }

    fn upper_hook() -> Hook<Rewrite> {
        Hook::document("upper", Stage::Layout)
            .reads_nodes([Kind::Text])
            .writes_nodes([Kind::Text])
    }

    struct Failing;

    impl Parser for Failing {
        fn extensions(&self) -> Vec<String> {
            vec!["txt".into()]
        }

        async fn parse(&self, _params: ParseParams, _ctx: &Context) -> PluginResult<ParseResult> {
            let n: Result<u8, _> = "not a number".parse();
            n?;
            unreachable!()
        }
    }

    fn plugin() -> Plugin {
        Plugin::new("upper", "1.0.0")
            .hook(upper_hook(), Upper)
            .parser(Failing)
    }

    fn init_params() -> crate::Setup {
        crate::Setup::with_settings(
            InitializeParams {
                protocol_version: PROTOCOL_VERSION.into(),
                host: ProgramInfo {
                    name: "test".into(),
                    version: "0".into(),
                },
                project: ProjectInfo::default(),
                stash: String::new(),
                site: SiteInfo {
                    title: Some("Docs".into()),
                    ..SiteInfo::default()
                },
                config: Default::default(),
            },
            Value::Null,
        )
    }

    fn doc() -> Document {
        let mut doc = Document::new("a.txt");
        doc.children.push(text("hello"));
        doc
    }

    struct Html;

    impl Renderer for Html {
        fn formats(&self) -> Vec<RenderFormat> {
            vec!["html".into()]
        }

        async fn render(
            &self,
            _params: RenderParams,
            _ctx: &Context,
        ) -> PluginResult<RenderResult> {
            Ok(RenderResult::default())
        }
    }

    #[test]
    fn capabilities_follow_the_parts() {
        let caps = plugin().capabilities();
        assert_eq!(caps.parse.unwrap().extensions, ["txt"]);
        assert!(caps.render.is_none());
        assert_eq!(
            caps.hooks,
            vec![HookDecl {
                id: "upper".into(),
                scope: Scope::Document,
                stage: Stage::Layout,
                reads: vec![Data::Node("text".into())],
                writes: vec![Data::Node("text".into())],
                priority: 500,
                formats: vec![],
            }]
        );
        assert_eq!(
            Plugin::new("empty", "0").capabilities(),
            Capabilities::default()
        );

        // A renderer adds the render capability and no hook.
        let caps = Plugin::new("site", "1.0.0").renderer(Html).capabilities();
        assert_eq!(caps.render.unwrap().formats, ["html".into()]);
        assert!(caps.hooks.is_empty());
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Event>>);

    impl EventSink for Recorder {
        fn send(&self, event: Event) -> BoxFuture<'_, ()> {
            self.0.lock().unwrap().push(event);
            Box::pin(async {})
        }
    }

    #[tokio::test]
    async fn in_process_calls_go_straight_to_the_parts() {
        let recorder = Arc::new(Recorder::default());
        let ctx = Context::new(recorder.clone(), &init_params());
        let plugin = plugin();
        let result = plugin
            .hook_document(
                HookDocumentParams {
                    hook: "upper".into(),
                    document: doc(),
                    ..HookDocumentParams::default()
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(result.document.unwrap().children, [text("HELLO")]);
        assert_eq!(
            recorder.0.lock().unwrap().as_slice(),
            [Event::Log(LogParams {
                level: LogLevel::Info,
                message: "site is Some(\"Docs\")".into()
            })]
        );
        let err = plugin
            .render(
                RenderParams {
                    document: doc(),
                    format: FormatInfo::default(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.message(), "this plugin has no renderer");
    }

    #[tokio::test]
    async fn shutdown_runs_the_callback_before_answering() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let ran = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ran);
        let plugin = plugin().on_shutdown(move |_ctx| flag.store(true, Ordering::SeqCst));
        let (host_side, plugin_side) = transport::memory();
        let server = tokio::spawn(serve_on(plugin, plugin_side));
        let (host, connection) = lsdocs_rpc::connect(host_side, Router::new(), Options::default());
        let client = tokio::spawn(connection.run());
        host.request::<request::Initialize>(&init_params().params)
            .await
            .unwrap();
        host.notify::<notification::Initialized>(&InitializedParams::default())
            .await
            .unwrap();
        assert!(!ran.load(Ordering::SeqCst));
        host.request::<request::Shutdown>(&()).await.unwrap();
        assert!(ran.load(Ordering::SeqCst));
        host.notify::<notification::Exit>(&()).await.unwrap();
        server.await.unwrap().unwrap();
        drop(host);
        let _ = client.await;
    }

    #[tokio::test]
    async fn served_over_rpc() {
        let (host_side, plugin_side) = transport::memory();
        let server = tokio::spawn(serve_on(plugin(), plugin_side));
        let (logs_tx, mut logs) = tokio::sync::mpsc::unbounded_channel();
        let router = Router::new().notification::<notification::Log, _>(move |p, _| {
            let _ = logs_tx.send(p.message);
        });
        let (host, connection) = lsdocs_rpc::connect(host_side, router, Options::default());
        let client = tokio::spawn(connection.run());

        // Phase requests before initialize are refused.
        let early = host
            .request::<request::Parse>(&ParseParams::default())
            .await;
        assert!(
            matches!(&early, Err(Error::Remote(e)) if e.code == ErrorCode::INVALID_REQUEST),
            "{early:?}"
        );

        let init = host
            .request::<request::Initialize>(&init_params().params)
            .await
            .unwrap();
        assert_eq!(init.plugin.name, "upper");
        assert_eq!(init.capabilities, plugin().capabilities());
        host.notify::<notification::Initialized>(&InitializedParams::default())
            .await
            .unwrap();

        // Hooks run by id.
        let upper = host
            .request::<request::HookDocument>(&HookDocumentParams {
                hook: "upper".into(),
                document: doc(),
                ..HookDocumentParams::default()
            })
            .await
            .unwrap();
        assert_eq!(upper.document.unwrap().children, [text("HELLO")]);
        assert_eq!(logs.recv().await.unwrap(), "site is Some(\"Docs\")");

        // A plugin error becomes an internal error with its message.
        let failed = host
            .request::<request::Parse>(&ParseParams {
                source: "a.txt".into(),
                text: String::new(),
                ..ParseParams::default()
            })
            .await;
        assert!(
            matches!(&failed, Err(Error::Remote(e)) if e.code == ErrorCode::INTERNAL_ERROR && e.message == "invalid digit found in string"),
            "{failed:?}"
        );

        // Phases the plugin lacks are not routed.
        let render = host
            .request::<request::Render>(&RenderParams {
                document: doc(),
                format: FormatInfo::default(),
            })
            .await;
        assert!(
            matches!(&render, Err(Error::Remote(e)) if e.code == ErrorCode::METHOD_NOT_FOUND),
            "{render:?}"
        );

        host.request::<request::Shutdown>(&()).await.unwrap();
        host.notify::<notification::Exit>(&()).await.unwrap();
        server.await.unwrap().unwrap();
        client.await.unwrap().unwrap();
    }

    // -----------------------------------------------------------------------
    // Hooks
    // -----------------------------------------------------------------------

    mod hook_tests {
        use super::*;
        use crate::hooks::{
            Collection, DocumentOutput, Hook, InspectDocument, ProjectOutput, Rewrite,
            RewriteDocument, RunProject,
        };
        use crate::shape::Shaped;
        use lsdocs_protocol::{
            CollectionItem, CollectionParams, Data, Empty, Entry, HookDecl, HookDocumentParams,
            HookProjectParams, InitializedParams, Scope, Stage,
        };
        use serde_json::json;
        use std::collections::BTreeMap;

        const NAV_ENTRIES: Collection<String> = Collection::new("nav-entries");
        const NAV_TREE: Collection<Vec<String>> = Collection::new("nav-tree");

        fn item<T: Shaped>(c: &Collection<T>) -> Data {
            Data::Collection(CollectionItem {
                name: c.name().into(),
                shape: T::shape(),
            })
        }

        struct Entries;

        impl InspectDocument for Entries {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                _ctx: &Context,
            ) -> PluginResult<()> {
                out.add(&NAV_ENTRIES, doc.title().unwrap_or_default())
            }
        }

        struct Tree;

        impl RunProject for Tree {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let entries = ctx.entries(&NAV_ENTRIES)?;
                out.add(&NAV_TREE, entries.iter().map(|e| e.value.clone()).collect())
            }
        }

        struct Apply;

        impl InspectDocument for Apply {
            async fn run(
                &self,
                _doc: &Document,
                out: &mut DocumentOutput,
                ctx: &Context,
            ) -> PluginResult<()> {
                let tree = ctx.entries(&NAV_TREE)?;
                out.set_metadata("nav", &tree[0].value)
            }
        }

        fn nav() -> Plugin {
            Plugin::new("transform-nav", "1.0.0")
                .hook(
                    Hook::document("entries", Stage::Layout)
                        .reads_nodes([Kind::Section])
                        .reads_metadata(&["title"])
                        .writes(&NAV_ENTRIES),
                    Entries,
                )
                .hook(
                    Hook::project("tree", Stage::Layout)
                        .reads(&NAV_ENTRIES)
                        .writes(&NAV_TREE),
                    Tree,
                )
                .hook(
                    Hook::document("apply", Stage::Layout)
                        .reads(&NAV_TREE)
                        .writes_metadata(&["nav"]),
                    Apply,
                )
        }

        fn decl(id: &str, scope: Scope, reads: Vec<Data>, writes: Vec<Data>) -> HookDecl {
            HookDecl {
                id: id.into(),
                scope,
                stage: Stage::Layout,
                reads,
                writes,
                priority: 500,
                formats: vec![],
            }
        }

        #[test]
        fn builder_declares_what_it_was_told() {
            assert_eq!(
                nav().capabilities().hooks,
                vec![
                    decl(
                        "entries",
                        Scope::Document,
                        vec![Data::Node("section".into()), Data::Metadata("title".into())],
                        vec![item(&NAV_ENTRIES)],
                    ),
                    decl(
                        "tree",
                        Scope::Project,
                        vec![item(&NAV_ENTRIES)],
                        vec![item(&NAV_TREE)],
                    ),
                    decl(
                        "apply",
                        Scope::Document,
                        vec![item(&NAV_TREE)],
                        vec![Data::Metadata("nav".into())],
                    ),
                ]
            );
        }

        #[test]
        fn builder_defaults_and_ordering() {
            let undeclared = Hook::project("p", Stage::Edit).decl();
            assert_eq!(undeclared.reads, vec![]);
            assert_eq!(undeclared.writes, vec![]);
            let inspect = Hook::document("d", Stage::Edit).decl();
            assert_eq!(inspect.reads, vec![]);
            assert_eq!(inspect.writes, vec![]);
            let rewrite: Hook<Rewrite> = Hook::document("r", Stage::Draft)
                .reads_role("py:*")
                .reads_custom(&["mermaid"])
                .writes_nodes([Kind::Heading, Kind::Text])
                .writes_custom(&["mermaid"])
                .priority(Priority::EARLY);
            let rewrite = rewrite.decl();
            assert_eq!(
                rewrite.reads,
                vec![
                    Data::Role("py:*".into()),
                    Data::Node("custom:mermaid".into())
                ]
            );
            assert_eq!(
                rewrite.writes,
                vec![
                    Data::Node("heading".into()),
                    Data::Node("text".into()),
                    Data::Node("custom:mermaid".into())
                ]
            );
            assert_eq!(rewrite.priority, 300);
            let generator = Hook::project("g", Stage::Draft).writes_documents().decl();
            assert_eq!(generator.writes, vec![Data::Documents(Empty {})]);
        }

        struct Toc(&'static str);

        impl InspectDocument for Toc {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                _ctx: &Context,
            ) -> PluginResult<()> {
                out.set_metadata(self.0, [doc.source.as_str()])?;
                out.remove_metadata("toc-old");
                out.depends_on("toc.toml");
                Ok(())
            }
        }

        fn toc(key: &'static str) -> Plugin {
            Plugin::new("toc", "1.0.0").hook(
                Hook::document("toc", Stage::Layout)
                    .reads_nodes([Kind::Heading])
                    .writes_metadata(&["toc", "toc-old"]),
                Toc(key),
            )
        }

        fn ctx_for(plugin: &Plugin) -> Context {
            testing::context(&testing::setup(plugin, InitializeParams::default()))
        }

        fn run_project(hook: &str) -> HookProjectParams {
            HookProjectParams {
                hook: hook.into(),
                ..HookProjectParams::default()
            }
        }

        fn run_doc(hook: &str) -> HookDocumentParams {
            HookDocumentParams {
                hook: hook.into(),
                document: doc(),
                ..HookDocumentParams::default()
            }
        }

        #[tokio::test]
        async fn inspect_hook_answers_with_metadata() {
            let plugin = toc("toc");
            let result = plugin
                .hook_document(run_doc("toc"), &ctx_for(&plugin))
                .await
                .unwrap();
            assert_eq!(result.document, None);
            assert_eq!(
                result.metadata,
                Some(BTreeMap::from([
                    ("toc".to_owned(), json!(["a.txt"])),
                    ("toc-old".to_owned(), Value::Null),
                ]))
            );
            assert_eq!(result.dependencies, ["toc.toml"]);
        }

        struct Shout;

        impl RewriteDocument for Shout {
            async fn run(
                &self,
                doc: &mut Document,
                out: &mut DocumentOutput<Rewrite>,
                _ctx: &Context,
            ) -> PluginResult<()> {
                for node in &mut doc.children {
                    if let doctree::Node::Text(t) = node {
                        t.value = t.value.to_uppercase();
                    }
                }
                doc.metadata.insert("shouted".into(), json!(true));
                out.diagnostic(Diagnostic {
                    message: "loud".into(),
                    ..Diagnostic::default()
                });
                Ok(())
            }
        }

        #[tokio::test]
        async fn rewrite_hook_answers_with_document() {
            let plugin = Plugin::new("shout", "1.0.0").hook(
                Hook::document("shout", Stage::Layout).writes_nodes([Kind::Text]),
                Shout,
            );
            let result = plugin
                .hook_document(run_doc("shout"), &ctx_for(&plugin))
                .await
                .unwrap();
            let document = result.document.unwrap();
            assert_eq!(document.children, [text("HELLO")]);
            assert_eq!(document.metadata["shouted"], json!(true));
            assert_eq!(result.metadata, None);
            assert_eq!(result.diagnostics[0].message, "loud");
        }

        #[tokio::test]
        async fn undeclared_metadata_key_is_an_error() {
            let plugin = toc("tocc");
            let err = plugin
                .hook_document(run_doc("toc"), &ctx_for(&plugin))
                .await
                .unwrap_err();
            assert!(err.message().contains("tocc"), "{err}");
        }

        #[tokio::test]
        async fn undeclared_collections_are_errors() {
            struct Sneaky;
            impl InspectDocument for Sneaky {
                async fn run(
                    &self,
                    _doc: &Document,
                    out: &mut DocumentOutput,
                    ctx: &Context,
                ) -> PluginResult<()> {
                    let read = ctx.entries(&NAV_TREE).map(|_| ()).unwrap_err();
                    assert!(read.message().contains("nav-tree"), "{read}");
                    out.add(&NAV_ENTRIES, "x".into())
                }
            }
            let plugin = Plugin::new("x", "0").hook(Hook::document("s", Stage::Layout), Sneaky);
            let err = plugin
                .hook_document(run_doc("s"), &ctx_for(&plugin))
                .await
                .unwrap_err();
            assert!(err.message().contains("nav-entries"), "{err}");
        }

        #[tokio::test]
        async fn writing_all_nodes_does_not_cover_collections() {
            struct Loud;
            impl RewriteDocument for Loud {
                async fn run(
                    &self,
                    _doc: &mut Document,
                    out: &mut DocumentOutput<Rewrite>,
                    _ctx: &Context,
                ) -> PluginResult<()> {
                    out.add_value("nav-entries", "x".into())
                }
            }
            let plugin = Plugin::new("x", "0")
                .hook(Hook::document("s", Stage::Layout).writes_all_nodes(), Loud);
            let err = plugin
                .hook_document(run_doc("s"), &ctx_for(&plugin))
                .await
                .unwrap_err();
            assert!(err.message().contains("nav-entries"), "{err}");
        }

        const COUNTS: Collection<u32> = Collection::new("counts");
        const SUMMARY: Collection<String> = Collection::new("summary");

        struct Count;

        impl InspectDocument for Count {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                _ctx: &Context,
            ) -> PluginResult<()> {
                out.add(&COUNTS, doc.children.len() as u32)
            }
        }

        #[derive(Default)]
        struct Sum(Arc<Mutex<Option<BTreeMap<String, u32>>>>);

        impl RunProject for Sum {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let counts: BTreeMap<String, u32> = ctx
                    .entries(&COUNTS)?
                    .iter()
                    .map(|e| (e.source.clone().unwrap_or_default(), e.value))
                    .collect();
                *self.0.lock().unwrap() = Some(counts.clone());
                out.add(&SUMMARY, serde_json::to_string(&counts)?)
            }
        }

        struct Show;

        impl InspectDocument for Show {
            async fn run(
                &self,
                _doc: &Document,
                out: &mut DocumentOutput,
                ctx: &Context,
            ) -> PluginResult<()> {
                let summary = ctx.entries(&SUMMARY)?;
                out.set_metadata("summary", &summary[0].value)
            }
        }

        #[tokio::test]
        async fn typed_collections_round_trip() {
            let seen = Arc::<Mutex<_>>::default();
            let plugin = Plugin::new("count", "1.0.0")
                .hook(Hook::document("count", Stage::Edit).writes(&COUNTS), Count)
                .hook(
                    Hook::project("sum", Stage::Edit)
                        .reads(&COUNTS)
                        .writes(&SUMMARY),
                    Sum(seen.clone()),
                )
                .hook(
                    Hook::document("show", Stage::Edit)
                        .reads(&SUMMARY)
                        .writes_metadata(&["summary"]),
                    Show,
                );
            let mut a = Document::new("a.md");
            a.children.push(text("x"));
            let mut b = Document::new("b.md");
            b.children.extend([text("x"), text("y")]);
            let out = testing::run_hooks(&plugin, vec![a, b]).await.unwrap();
            assert_eq!(
                *seen.lock().unwrap(),
                Some(BTreeMap::from([
                    ("a.md".to_owned(), 1),
                    ("b.md".to_owned(), 2)
                ]))
            );
            for document in out {
                assert_eq!(
                    document.metadata["summary"],
                    json!(r#"{"a.md":1,"b.md":2}"#)
                );
            }
        }

        #[tokio::test]
        async fn run_hooks_follows_stage_and_priority_order() {
            struct Append(&'static str);
            impl InspectDocument for Append {
                async fn run(
                    &self,
                    doc: &Document,
                    out: &mut DocumentOutput,
                    _ctx: &Context,
                ) -> PluginResult<()> {
                    let mut trace = doc
                        .metadata
                        .get("trace")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    trace.push_str(self.0);
                    out.set_metadata("trace", trace)
                }
            }
            // Declared out of stage and priority order.
            let plugin = Plugin::new("order", "0")
                .hook(
                    Hook::document("edit-late", Stage::Edit)
                        .priority(Priority::LATE)
                        .writes_metadata(&["trace"]),
                    Append("L"),
                )
                .hook(
                    Hook::document("late", Stage::Layout).writes_metadata(&["trace"]),
                    Append("d"),
                )
                .hook(
                    Hook::document("early", Stage::Draft).writes_metadata(&["trace"]),
                    Append("s"),
                )
                .hook(
                    Hook::document("middle", Stage::Edit).writes_metadata(&["trace"]),
                    Append("r"),
                );
            let out = testing::run_hooks(&plugin, vec![Document::new("a.md")])
                .await
                .unwrap();
            assert_eq!(out[0].metadata["trace"], json!("srLd"));
        }

        #[tokio::test]
        async fn another_type_reads_the_same_collection() {
            const AS_JSON: Collection<Value> = Collection::new("nav-tree");
            struct Raw;
            impl InspectDocument for Raw {
                async fn run(
                    &self,
                    _doc: &Document,
                    out: &mut DocumentOutput,
                    ctx: &Context,
                ) -> PluginResult<()> {
                    let typed = ctx.entries(&NAV_TREE)?;
                    let raw = ctx.entries(&AS_JSON)?;
                    assert_eq!(typed[0].value, ["A", "B"]);
                    assert_eq!(typed[0].from, "nav");
                    out.set_metadata("raw", &raw[0].value)
                }
            }
            let reader = Plugin::new("reader", "1.0.0").hook(
                Hook::document("raw", Stage::Layout)
                    .reads(&AS_JSON)
                    .reads(&NAV_TREE)
                    .writes_metadata(&["raw"]),
                Raw,
            );
            let ctx = ctx_for(&reader);
            reader
                .collection(
                    CollectionParams {
                        format: FormatInfo::default(),
                        name: "nav-tree".into(),
                        entries: vec![Entry {
                            from: "nav".into(),
                            source: None,
                            value: json!(["A", "B"]),
                        }],
                    },
                    &ctx,
                )
                .await
                .unwrap();
            let result = reader.hook_document(run_doc("raw"), &ctx).await.unwrap();
            assert_eq!(result.metadata.unwrap()["raw"], json!(["A", "B"]));
        }

        #[tokio::test]
        async fn project_hooks_answer_with_entries_and_documents() {
            struct Gen;
            impl RunProject for Gen {
                async fn run(&self, out: &mut ProjectOutput, _ctx: &Context) -> PluginResult<()> {
                    out.add(&NAV_TREE, vec!["A".into()])?;
                    out.document(Document::new("gen.md"));
                    out.add(
                        &crate::FILES,
                        lsdocs_protocol::FileEntry::new(
                            "x.txt",
                            lsdocs_protocol::FileContent::Bytes(b"x".to_vec()),
                        ),
                    )?;
                    Ok(())
                }
            }
            let plugin = Plugin::new("gen", "1.0.0").hook(
                Hook::project("gen", Stage::Draft)
                    .writes(&NAV_TREE)
                    .writes(&crate::FILES)
                    .writes_documents(),
                Gen,
            );
            let result = plugin
                .hook_project(run_project("gen"), &ctx_for(&plugin))
                .await
                .unwrap();
            assert_eq!(result.entries["nav-tree"], [json!(["A"])]);
            assert_eq!(result.documents[0].source, "gen.md");
            assert_eq!(result.entries["files"][0]["path"], "x.txt");

            let undeclared = Plugin::new("gen", "1.0.0").hook(
                Hook::project("gen", Stage::Draft)
                    .writes(&NAV_TREE)
                    .writes(&crate::FILES),
                Gen,
            );
            let err = undeclared
                .hook_project(run_project("gen"), &ctx_for(&undeclared))
                .await
                .unwrap_err();
            assert!(err.message().contains("documents"), "{err}");
        }

        /// Replaces each directive it is sent with its name.
        struct Name;

        impl RewriteDocument for Name {
            async fn run(
                &self,
                document: &mut Document,
                _out: &mut DocumentOutput<Rewrite>,
                _ctx: &Context,
            ) -> PluginResult<()> {
                for node in &mut document.children {
                    if let doctree::Node::Directive(d) = node {
                        *node = text(&d.name);
                    }
                }
                Ok(())
            }
        }

        /// A plugin whose hook reads the directives its settings name, and
        /// is left out if they name none.
        fn named_in_settings() -> Plugin {
            Plugin::new("names", "1.0.0").hook_with(
                "names",
                |setup| {
                    let names = setup.settings["names"].as_array()?;
                    Some(
                        names
                            .iter()
                            .filter_map(Value::as_str)
                            .fold(Hook::document("names", Stage::Draft), |h, name| {
                                h.reads_directive(name)
                            })
                            .writes_nodes([Kind::Text]),
                    )
                },
                Name,
            )
        }

        fn directive(name: &str) -> doctree::Node {
            lsdocs_protocol::doctree::Directive {
                name: name.into(),
                ..Default::default()
            }
            .into()
        }

        #[tokio::test]
        async fn hooks_follow_the_settings() {
            let plugin = named_in_settings();
            let setup = Setup::with_settings(
                InitializeParams::default(),
                json!({ "names": ["recipe", "bug"] }),
            );
            let hooks = plugin.capabilities_for(&setup).hooks;
            assert_eq!(hooks.len(), 1);
            assert_eq!(
                hooks[0].reads,
                [
                    Data::Directive("recipe".into()),
                    Data::Directive("bug".into())
                ]
            );
            let page = |source: &str, name: &str| {
                let mut doc = Document::new(source);
                doc.children = vec![directive(name)];
                doc
            };
            let ran = testing::run_hooks_in(
                &plugin,
                &testing::context(&setup),
                vec![page("a.md", "bug"), page("b.md", "other")],
            )
            .await
            .unwrap();
            assert_eq!(ran[0].0.children, [text("bug")]);
            assert_eq!(ran[1].0.children, [directive("other")], "not sent");
        }

        #[tokio::test]
        async fn a_hook_can_be_left_out() {
            let plugin = named_in_settings();
            let setup = plugin.setup(&InitializeParams::default()).unwrap();
            assert_eq!(plugin.capabilities_for(&setup).hooks, []);
            assert_eq!(plugin.capabilities().hooks, []);
            let err = plugin
                .hook_document(run_doc("names"), &testing::context(&setup))
                .await
                .unwrap_err();
            assert!(err.message().contains("`names`"), "{err}");
        }

        /// `declare` sees the session's settings only, so it need not take
        /// null ones.
        #[test]
        fn a_session_declares_hooks_for_its_own_settings() {
            let plugin = Plugin::new("x", "0").hook_with(
                "h",
                |setup| {
                    assert!(!setup.settings.is_null(), "declared for no session");
                    Some(Hook::document("h", Stage::Draft).writes_nodes([Kind::Text]))
                },
                Name,
            );
            let setup = Setup::with_settings(InitializeParams::default(), json!({}));
            assert_eq!(plugin.capabilities_for(&setup).hooks.len(), 1);
        }

        /// One of two hooks with an id is left out: the other one runs.
        #[tokio::test]
        async fn hooks_may_share_an_id_in_different_sessions() {
            let plugin = Plugin::new("x", "0")
                .hook_with("h", |_| None::<Hook<Project>>, Tree)
                .hook(
                    Hook::document("h", Stage::Draft).writes_nodes([Kind::Text]),
                    Name,
                );
            let setup = plugin.setup(&InitializeParams::default()).unwrap();
            let mut params = run_doc("h");
            params.document.children = vec![directive("bug")];
            let result = plugin
                .hook_document(params, &testing::context(&setup))
                .await
                .unwrap();
            assert_eq!(result.document.unwrap().children, [text("bug")]);
        }

        /// Checked with the output prefix the session has.
        #[test]
        fn setup_checks_hooks_declared_for_the_prefix() {
            let err = Plugin::new("x", "0")
                .output_prefix(|_| Ok(Some("v1".into())))
                .hook_with(
                    "h",
                    |setup| {
                        setup.output_prefix.as_ref()?;
                        Some(
                            Hook::document("h", Stage::Draft)
                                .reads_directive("a b")
                                .writes_nodes([Kind::Text]),
                        )
                    },
                    Name,
                )
                .setup(&InitializeParams::default())
                .unwrap_err();
            assert!(err.contains("a b"), "{err}");
        }

        #[test]
        fn setup_checks_hooks_from_settings() {
            // The declaration sees the settings the plugin's loader reads.
            let with = |id: &'static str, plugin: Plugin| {
                plugin
                    .settings(|_| {
                        Ok(config::Loaded {
                            settings: json!({ "id": "a b" }),
                            ..Default::default()
                        })
                    })
                    .hook_with(
                        id,
                        |setup| {
                            Some(
                                Hook::document("h", Stage::Draft)
                                    .reads_directive(setup.settings["id"].as_str()?)
                                    .writes_nodes([Kind::Text]),
                            )
                        },
                        Name,
                    )
                    .setup(&InitializeParams::default())
                    .unwrap_err()
            };
            let malformed = with("h", Plugin::new("x", "0"));
            assert!(malformed.contains("a b"), "{malformed}");
            let renamed = with("other", Plugin::new("x", "0"));
            assert!(
                renamed.contains("`other`") && renamed.contains("`h`"),
                "{renamed}"
            );
            let twice = with(
                "h",
                Plugin::new("x", "0").hook(
                    Hook::document("h", Stage::Draft).writes_nodes([Kind::Text]),
                    Name,
                ),
            );
            assert!(twice.contains("two hooks have the id `h`"), "{twice}");
        }

        #[test]
        fn bad_names_fail_setup() {
            let plugin = Plugin::new("x", "0").hook(
                Hook::project("p", Stage::Edit).writes(&Collection::<u8>::new("a b")),
                Tree,
            );
            let err = plugin.setup(&InitializeParams::default()).unwrap_err();
            assert!(err.contains("a b"), "{err}");
            let plugin = Plugin::new("x", "0").hook(
                Hook::document("d", Stage::Edit).writes_metadata(&[""]),
                Toc("toc"),
            );
            assert!(plugin.setup(&InitializeParams::default()).is_err());
        }

        #[test]
        fn duplicate_hook_ids_fail_setup() {
            let plugin = toc("toc").hook(Hook::document("toc", Stage::Edit), Entries);
            let err = plugin.setup(&InitializeParams::default()).unwrap_err();
            assert!(err.contains("`toc`"), "{err}");
        }

        #[tokio::test]
        async fn unknown_hook_id_is_an_error() {
            let plugin = toc("toc");
            let ctx = ctx_for(&plugin);
            let err = plugin
                .hook_document(run_doc("nope"), &ctx)
                .await
                .unwrap_err();
            assert!(err.message().contains("nope"), "{err}");
            let err = plugin
                .hook_project(run_project("toc"), &ctx)
                .await
                .unwrap_err();
            assert!(err.message().contains("toc"), "{err}");
        }

        #[test]
        fn defines_are_declared_per_session() {
            use lsdocs_protocol::{Defines, Definition, DirectiveSyntax};
            let plugin = Plugin::new("x", "0").defines(|setup: &Setup| Defines {
                directives: vec![Definition {
                    syntax: DirectiveSyntax {
                        name: setup.params.config.name.clone(),
                        ..DirectiveSyntax::default()
                    },
                    is_override: true,
                }],
                ..Defines::default()
            });
            let mut params = InitializeParams::default();
            params.config.name = "note".into();
            let setup = plugin.setup(&params).unwrap();
            let defines = plugin.capabilities_for(&setup).defines;
            assert_eq!(defines.directives[0].syntax.name, "note");
            assert!(defines.directives[0].is_override);
        }

        #[tokio::test]
        async fn hook_requests_over_the_wire() {
            let (host_side, plugin_side) = transport::memory();
            let server = tokio::spawn(serve_on(toc("toc"), plugin_side));
            let (host, connection) =
                lsdocs_rpc::connect(host_side, Router::new(), Options::default());
            let client = tokio::spawn(connection.run());

            let early = host.request::<request::HookDocument>(&run_doc("toc")).await;
            assert!(
                matches!(&early, Err(Error::Remote(e)) if e.code == ErrorCode::INVALID_REQUEST),
                "{early:?}"
            );
            let init = host
                .request::<request::Initialize>(&init_params().params)
                .await
                .unwrap();
            assert_eq!(init.capabilities.hooks, toc("toc").capabilities().hooks);
            host.notify::<notification::Initialized>(&InitializedParams::default())
                .await
                .unwrap();

            let result = host
                .request::<request::HookDocument>(&run_doc("toc"))
                .await
                .unwrap();
            assert_eq!(result.metadata.unwrap()["toc"], json!(["a.txt"]));
            host.request::<request::Collection>(&CollectionParams {
                format: FormatInfo::default(),
                name: "nav-tree".into(),
                entries: vec![],
            })
            .await
            .unwrap();
            let unknown = host
                .request::<request::HookProject>(&run_project("x"))
                .await;
            assert!(
                matches!(&unknown, Err(Error::Remote(e)) if e.code == ErrorCode::INTERNAL_ERROR),
                "{unknown:?}"
            );

            host.request::<request::Shutdown>(&()).await.unwrap();
            host.notify::<notification::Exit>(&()).await.unwrap();
            server.await.unwrap().unwrap();
            client.await.unwrap().unwrap();
        }

        fn temp_dir(name: &str) -> std::path::PathBuf {
            let dir =
                std::env::temp_dir().join(format!("lsdocs-sdk-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            dir
        }

        /// Runs `write` on a few threads at once, and `read` until they end.
        fn at_once(write: impl Fn(u8) + Sync, read: impl Fn()) {
            std::thread::scope(|scope| {
                let writers: Vec<_> = (1..4)
                    .map(|n| {
                        let write = &write;
                        scope.spawn(move || write(n))
                    })
                    .collect();
                while writers.iter().any(|w| !w.is_finished()) {
                    read();
                }
            });
        }

        /// Requests of several formats may write the same file at once,
        /// while one of them has it read already.
        #[test]
        fn the_same_stash_file_is_not_touched() {
            let dir = temp_dir("stash-same");
            let stash = Stash::new(&dir);
            for n in 0..30 {
                let path = format!("{n}.css");
                at_once(
                    |_| {
                        stash.write(&path, &vec![n; 300_000]).unwrap();
                        let bytes = std::fs::read(dir.join(&path)).unwrap();
                        assert_eq!(bytes, vec![n; 300_000]);
                    },
                    || {},
                );
            }
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Should they differ, who reads it gets all of what one wrote.
        #[test]
        fn stash_files_are_whole() {
            let dir = temp_dir("stash-whole");
            let stash = Stash::new(&dir);
            let content = |n: u8| vec![n; 300_000];
            stash.write("a/b.css", &content(0)).unwrap();
            at_once(
                |n| {
                    for i in 0..30 {
                        stash.write("a/b.css", &content(n + i % 2)).unwrap();
                    }
                },
                || {
                    // Windows may refuse it while it is replaced.
                    if let Ok(bytes) = std::fs::read(dir.join("a/b.css")) {
                        assert_eq!(bytes.len(), 300_000);
                        assert!(bytes.iter().all(|b| *b == bytes[0]));
                    }
                },
            );
            // Nothing else is left there.
            assert_eq!(std::fs::read_dir(dir.join("a")).unwrap().count(), 1);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_format_has_a_valid_name() {
            struct Named(&'static str);
            impl Renderer for Named {
                fn formats(&self) -> Vec<RenderFormat> {
                    vec![self.0.into()]
                }
                async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
                    Ok(RenderResult::default())
                }
            }
            let setup = |name| {
                Plugin::new("p", "0")
                    .renderer(Named(name))
                    .setup(&InitializeParams::default())
            };
            assert!(setup("one-page").is_ok());
            let err = setup("../up").map(|_| ()).unwrap_err();
            assert!(err.contains("`../up`"), "{err}");
        }

        #[test]
        fn stash_rejects_escaping_paths() {
            let dir = temp_dir("stash");
            let stash = Stash::new(&dir);
            for bad in ["../x", "/etc/x", "", "a/../../x", "./a", "a\\b"] {
                assert!(stash.write(bad, b"x").is_err(), "{bad}");
            }
            let file = stash.write("i/a.svg", b"<svg/>").unwrap();
            assert_eq!(
                file.0,
                lsdocs_protocol::FileContent::Stash("i/a.svg".into())
            );
            assert_eq!(std::fs::read(dir.join("i/a.svg")).unwrap(), b"<svg/>");
            assert_eq!(stash.read(&file).unwrap(), b"<svg/>");
            let absolute = crate::shape::File(lsdocs_protocol::FileContent::Stash(
                dir.join("i/a.svg").to_string_lossy().into_owned(),
            ));
            assert_eq!(stash.read(&absolute).unwrap(), b"<svg/>");
            let bytes = crate::shape::File(lsdocs_protocol::FileContent::Bytes(b"b".to_vec()));
            assert_eq!(stash.read(&bytes).unwrap(), b"b");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn the_session_stash_comes_from_initialize() {
            let dir = temp_dir("session");
            let plugin = toc("toc");
            let params = InitializeParams {
                stash: dir.to_string_lossy().into_owned(),
                ..InitializeParams::default()
            };
            let ctx = testing::context(&testing::setup(&plugin, params));
            assert_eq!(ctx.stash().dir(), Some(dir.as_path()));
            assert!(ctx_for(&plugin).stash().write("a", b"x").is_err());
        }

        #[test]
        fn unread_comes_from_initialized() {
            let plugin = nav();
            let ctx = ctx_for(&plugin);
            assert!(!ctx.is_unread(&NAV_TREE));
            plugin.initialized(
                InitializedParams {
                    unread: vec!["nav-tree".into()],
                    ..InitializedParams::default()
                },
                &ctx,
            );
            assert!(ctx.is_unread(&NAV_TREE));
            assert!(!ctx.is_unread(&NAV_ENTRIES));
        }

        fn versioned(version: Option<&str>) -> InitializeParams {
            InitializeParams {
                project: lsdocs_protocol::ProjectInfo {
                    version: version.map(Into::into),
                    ..lsdocs_protocol::ProjectInfo::default()
                },
                ..InitializeParams::default()
            }
        }

        fn prefixed() -> Plugin {
            Plugin::new("versions", "1.0.0").output_prefix(|s| Ok(s.params.project.version.clone()))
        }

        #[test]
        fn output_prefix_reaches_capabilities() {
            let plugin = prefixed();
            let setup = plugin.setup(&versioned(Some("2.1"))).unwrap();
            assert_eq!(setup.output_prefix.as_deref(), Some("2.1"));
            assert_eq!(
                plugin.capabilities_for(&setup).output_prefix.as_deref(),
                Some("2.1")
            );
            let none = toc("toc");
            let setup = none.setup(&versioned(Some("2.1"))).unwrap();
            assert_eq!(none.capabilities_for(&setup).output_prefix, None);
        }

        #[test]
        fn bad_output_prefix_fails_setup() {
            let err = prefixed().setup(&versioned(Some(".."))).unwrap_err();
            assert!(err.contains(".."), "{err}");
            let failing = Plugin::new("versions", "1.0.0")
                .output_prefix(|_| Err("no `[project] version`".into()));
            let err = failing.setup(&versioned(None)).unwrap_err();
            assert!(err.contains("[project] version"), "{err}");
        }

        #[test]
        fn initialized_site_replaces_initialize_site() {
            let plugin = nav();
            let params = InitializeParams {
                site: SiteInfo {
                    title: Some("T".into()),
                    base_url: Some("https://x.org/".into()),
                },
                ..InitializeParams::default()
            };
            let ctx = testing::context(&testing::setup(&plugin, params));
            assert_eq!(ctx.site().base_url.as_deref(), Some("https://x.org/"));
            assert_eq!(ctx.output_prefix(), None);
            let copy = ctx.clone();
            plugin.initialized(
                InitializedParams {
                    unread: vec![],
                    site: Some(SiteInfo {
                        title: Some("T".into()),
                        base_url: Some("https://x.org/2.1/".into()),
                    }),
                    output_prefix: Some("2.1".into()),
                    ..InitializedParams::default()
                },
                &ctx,
            );
            // Clones share the session: a hook's context sees it too.
            assert_eq!(copy.site().base_url.as_deref(), Some("https://x.org/2.1/"));
            assert_eq!(copy.output_prefix().as_deref(), Some("2.1"));
        }

        #[tokio::test]
        async fn testing_run_stamps_from_and_source() {
            let plugin = Plugin::new("count", "1.0.0")
                .hook(Hook::document("count", Stage::Edit).writes(&COUNTS), Count)
                .hook(
                    Hook::project("sum", Stage::Edit)
                        .reads(&COUNTS)
                        .writes(&SUMMARY),
                    Sum::default(),
                );
            let ctx = ctx_for(&plugin);
            let mut a = Document::new("b.md");
            a.children.push(text("x"));
            let run = testing::run(&plugin, &ctx, vec![a, Document::new("a.md")])
                .await
                .unwrap();
            let counts = run.entries("counts");
            assert_eq!(
                counts
                    .iter()
                    .map(|e| (e.from.as_str(), e.source.as_deref(), e.value.clone()))
                    .collect::<Vec<_>>(),
                [
                    ("count", Some("b.md"), json!(1)),
                    ("count", Some("a.md"), json!(0)),
                ]
            );
            assert_eq!(run.entries("summary")[0].source, None);
        }

        #[tokio::test]
        async fn unwritten_collections_are_delivered_empty() {
            struct Empty0;
            impl RunProject for Empty0 {
                async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                    let n = ctx.entries(&COUNTS)?.len();
                    out.diagnostic(Diagnostic {
                        message: n.to_string(),
                        ..Diagnostic::default()
                    });
                    Ok(())
                }
            }
            let plugin =
                Plugin::new("x", "0").hook(Hook::project("p", Stage::Edit).reads(&COUNTS), Empty0);
            let run = testing::run(&plugin, &ctx_for(&plugin), vec![])
                .await
                .unwrap();
            assert_eq!(run.project_diagnostics[0].message, "0");
        }

        #[test]
        fn parsers_declare_builtins_and_renderers_collections() {
            use lsdocs_protocol::{Builtins, DirectiveSyntax};
            struct Rst;
            impl Parser for Rst {
                fn extensions(&self) -> Vec<String> {
                    vec!["rst".into()]
                }
                fn builtins(&self) -> Builtins {
                    Builtins {
                        directives: vec![DirectiveSyntax {
                            name: "note".into(),
                            ..DirectiveSyntax::default()
                        }],
                        roles: vec![],
                    }
                }
                async fn parse(
                    &self,
                    params: ParseParams,
                    _ctx: &Context,
                ) -> PluginResult<ParseResult> {
                    Ok(ParseResult {
                        document: Document::new(params.source),
                        ..ParseResult::default()
                    })
                }
            }
            struct Html(Vec<Data>);
            impl Renderer for Html {
                fn formats(&self) -> Vec<RenderFormat> {
                    vec!["html".into()]
                }
                fn reads(&self) -> Vec<Data> {
                    self.0.clone()
                }
                async fn render(
                    &self,
                    _params: RenderParams,
                    ctx: &Context,
                ) -> PluginResult<RenderResult> {
                    let mut result = RenderResult::default();
                    let n = ctx.entries(&NAV_TREE)?.len();
                    result.add(&SUMMARY, n.to_string())?;
                    Ok(result)
                }
            }
            let plugin = Plugin::new("p", "0")
                .parser(Rst)
                .renderer(Html(vec![NAV_TREE.data()]));
            let caps = plugin.capabilities();
            assert_eq!(caps.parse.unwrap().builtins.directives[0].name, "note");
            assert_eq!(caps.render.unwrap().reads, vec![item(&NAV_TREE)]);
            assert!(plugin.setup(&InitializeParams::default()).is_ok());
            let bad = Plugin::new("p", "0").renderer(Html(vec![Data::Node("x".into())]));
            assert!(bad.setup(&InitializeParams::default()).is_err());
        }

        #[tokio::test]
        async fn renderers_read_declared_collections() {
            struct Html;
            impl Renderer for Html {
                fn formats(&self) -> Vec<RenderFormat> {
                    vec!["html".into()]
                }
                fn reads(&self) -> Vec<Data> {
                    vec![NAV_TREE.data()]
                }
                async fn render(
                    &self,
                    _params: RenderParams,
                    ctx: &Context,
                ) -> PluginResult<RenderResult> {
                    let mut result = RenderResult::default();
                    let tree = ctx.entries(&NAV_TREE)?;
                    result.add(&SUMMARY, tree[0].value.join(","))?;
                    Ok(result)
                }
            }
            let plugin = Plugin::new("p", "0").renderer(Html);
            let ctx = ctx_for(&plugin);
            plugin
                .collection(
                    CollectionParams {
                        format: FormatInfo::default(),
                        name: "nav-tree".into(),
                        entries: vec![Entry {
                            from: "nav".into(),
                            source: None,
                            value: json!(["A", "B"]),
                        }],
                    },
                    &ctx,
                )
                .await
                .unwrap();
            let result = plugin
                .render(
                    RenderParams {
                        document: doc(),
                        format: FormatInfo::default(),
                    },
                    &ctx,
                )
                .await
                .unwrap();
            assert_eq!(result.entries["summary"], [json!("A,B")]);
        }

        fn pdf() -> FormatInfo {
            FormatInfo {
                name: "pdf".into(),
                markup: "typst".into(),
            }
        }

        fn nav_for(format: FormatInfo, title: &str) -> CollectionParams {
            CollectionParams {
                name: "nav-tree".into(),
                entries: vec![Entry {
                    from: "nav".into(),
                    source: None,
                    value: json!([title]),
                }],
                format,
            }
        }

        /// Sets `nav` to what it reads, after a while.
        struct ReadNav;
        impl InspectDocument for ReadNav {
            async fn run(
                &self,
                _doc: &Document,
                out: &mut DocumentOutput,
                ctx: &Context,
            ) -> PluginResult<()> {
                let before = ctx.entries(&NAV_TREE)?[0].value.clone();
                tokio::task::yield_now().await;
                assert_eq!(before, ctx.entries(&NAV_TREE)?[0].value);
                out.set_metadata("nav", &before)
            }
        }

        fn nav_reader() -> Plugin {
            Plugin::new("reader", "0").hook(
                Hook::document("read", Stage::Layout)
                    .reads(&NAV_TREE)
                    .writes_metadata(&["nav"]),
                ReadNav,
            )
        }

        async fn read_nav(plugin: &Plugin, ctx: &Context, format: FormatInfo) -> Value {
            let params = HookDocumentParams {
                format,
                ..run_doc("read")
            };
            let result = plugin.hook_document(params, ctx).await.unwrap();
            result.metadata.unwrap()["nav"].clone()
        }

        #[tokio::test]
        async fn collections_are_kept_by_format() {
            let plugin = nav_reader();
            let ctx = ctx_for(&plugin);
            let html = FormatInfo::default;
            for params in [nav_for(html(), "web"), nav_for(pdf(), "book")] {
                plugin.collection(params, &ctx).await.unwrap();
            }
            assert_eq!(read_nav(&plugin, &ctx, html()).await, json!(["web"]));
            assert_eq!(read_nav(&plugin, &ctx, pdf()).await, json!(["book"]));
            plugin
                .collection(nav_for(pdf(), "second"), &ctx)
                .await
                .unwrap();
            assert_eq!(read_nav(&plugin, &ctx, html()).await, json!(["web"]));
            assert_eq!(read_nav(&plugin, &ctx, pdf()).await, json!(["second"]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_hooks_read_their_own() {
            let plugin = Arc::new(nav_reader());
            let ctx = ctx_for(&plugin);
            for params in [
                nav_for(FormatInfo::default(), "html"),
                nav_for(pdf(), "pdf"),
            ] {
                plugin.collection(params, &ctx).await.unwrap();
            }
            let mut runs = tokio::task::JoinSet::new();
            for i in 0..100 {
                let (plugin, ctx) = (plugin.clone(), ctx.clone());
                let format = if i % 2 == 0 {
                    FormatInfo::default()
                } else {
                    pdf()
                };
                runs.spawn(async move {
                    let name = format.name.clone();
                    (read_nav(&plugin, &ctx, format).await, name)
                });
            }
            while let Some(run) = runs.join_next().await {
                let (read, format) = run.unwrap();
                assert_eq!(read, json!([format]));
            }
        }

        #[tokio::test]
        async fn format_needs_a_declaration() {
            struct Ask;
            impl InspectDocument for Ask {
                async fn run(
                    &self,
                    _doc: &Document,
                    out: &mut DocumentOutput,
                    ctx: &Context,
                ) -> PluginResult<()> {
                    out.set_metadata("format", &ctx.format()?.markup)
                }
            }
            let hook = || Hook::document("ask", Stage::Layout).writes_metadata(&["format"]);
            let run = |hook| async move {
                let plugin = Plugin::new("ask", "0").hook(hook, Ask);
                let params = HookDocumentParams {
                    format: pdf(),
                    ..run_doc("ask")
                };
                plugin.hook_document(params, &ctx_for(&plugin)).await
            };
            let err = run(hook()).await.unwrap_err();
            assert!(err.message().contains("reads_format"), "{err}");
            let result = run(hook().reads_format()).await.unwrap();
            assert_eq!(result.metadata.unwrap()["format"], json!("typst"));
        }

        #[test]
        fn a_hook_declares_its_formats() {
            let plugin = Plugin::new("x", "0").hook(
                Hook::document("read", Stage::Layout)
                    .reads(&NAV_TREE)
                    .writes_metadata(&["nav"])
                    .formats(&["html"]),
                ReadNav,
            );
            let caps = serde_json::to_value(plugin.capabilities()).unwrap();
            assert_eq!(caps["hooks"][0]["formats"], json!(["html"]));
        }

        #[tokio::test]
        async fn testing_runs_the_hooks_of_its_format() {
            let plugin = Plugin::new("count", "0").hook(
                Hook::document("count", Stage::Edit)
                    .writes(&COUNTS)
                    .formats(&["html"]),
                Count,
            );
            let setup = testing::setup(&plugin, InitializeParams::default());
            let docs = || vec![Document::new("a.md")];
            let run = testing::run(&plugin, &testing::context(&setup), docs())
                .await
                .unwrap();
            assert_eq!(run.entries("counts").len(), 1);
            let run = testing::run(&plugin, &testing::context_for(&setup, pdf()), docs())
                .await
                .unwrap();
            assert_eq!(run.entries("counts").len(), 0);
        }
    }
}

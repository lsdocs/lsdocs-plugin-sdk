//! Write lsdocs plugins in Rust.
//!
//! Implement one or more of [`Parser`], [`Transformer`] and [`Renderer`],
//! bundle them into a [`Plugin`], and hand it to [`main`]:
//!
//! ```no_run
//! use lsdocs_plugin_sdk::{Context, Plugin, PluginResult, Transformer};
//! use lsdocs_plugin_sdk::protocol::{RenderTransformEachParams, RenderTransformEachResult};
//!
//! struct Shout;
//!
//! impl Transformer for Shout {
//!     fn nodes(&self) -> Vec<String> {
//!         vec!["text".into()]
//!     }
//!
//!     async fn apply(
//!         &self,
//!         params: RenderTransformEachParams,
//!         ctx: &Context,
//!     ) -> PluginResult<RenderTransformEachResult> {
//!         ctx.info("shouting").await;
//!         Ok(RenderTransformEachResult { document: params.document, ..Default::default() })
//!     }
//! }
//!
//! fn main() -> std::process::ExitCode {
//!     lsdocs_plugin_sdk::main(Plugin::new("shout", "0.1.0").transformer(Shout))
//! }
//! ```
//!
//! The capabilities sent to the host follow from what the plugin
//! implements. [`main`] speaks the protocol over stdio, or over the pipe in
//! `LSDOCS_PIPE` when the host sets it, and returns when the host says
//! `exit` or closes the connection.
//!
//! The host can also run a [`Plugin`] in-process, calling [`Plugin::parse`]
//! and friends directly with no serialization.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};

pub mod config;
pub mod fragment;
pub mod hooks;
pub mod links;
pub use hooks::{
    DocumentOutput, ExportHandle, Handler, Hook, Inspect, InspectDocument, Kind, PerDocument,
    Project, ProjectOutput, Rewrite, RewriteDocument, RunProject, Whole,
};
use hooks::{Exports, HookFn, Registered};
pub use lsdocs_protocol as protocol;
pub use lsdocs_protocol::doctree;
use lsdocs_protocol::doctree::Value;
use lsdocs_protocol::{
    Capabilities, ConfigInfo, Defines, Diagnostic, DiagnosticsParams, ExportParams, HookDecl,
    HookDocumentParams, HookDocumentResult, HookProjectParams, HookProjectResult, HostParseParams,
    InitializeParams, InitializeResult, LogLevel, LogParams, PROTOCOL_VERSION, ParseCapability,
    ParseParams, ParseResult, ParseTransformAllResult, ParseTransformEachParams,
    ParseTransformEachResult, ProgramInfo, ProgressParams, ProjectInfo, RenderCapability,
    RenderParams, RenderResult, RenderTransformAllParams, RenderTransformAllResult,
    RenderTransformEachParams, RenderTransformEachResult, SiteInfo, Syntax, notification, request,
};
/// Tracing target for wire logs; enable it at TRACE level to log every
/// protocol message.
pub use lsdocs_rpc::trace::TARGET as TRACE_TARGET;
use lsdocs_rpc::transport::{self, Transport, pipe};
use lsdocs_rpc::{ErrorCode, Options, Peer, Router, RpcError};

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

    /// Parses one file.
    fn parse(
        &self,
        params: ParseParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<ParseResult>> + Send;
}

/// Rewrites documents, optionally using data collected from every document
/// first.
pub trait Transformer: Send + Sync + 'static {
    /// Whether to run the collect pass. If true, [`Transformer::read`] is
    /// called for every document before any [`Transformer::apply`], and
    /// `apply` receives everything collected.
    const READS: bool = false;

    /// Node kinds this transformer looks at, e.g. `["heading"]`. The host
    /// skips documents containing none of them. Empty means every document.
    fn nodes(&self) -> Vec<String> {
        Vec::new()
    }

    /// Gathers data from one document. Only called if
    /// [`Transformer::READS`] is true.
    fn read(
        &self,
        _params: ParseTransformEachParams,
        _ctx: &Context,
    ) -> impl Future<Output = PluginResult<ParseTransformEachResult>> + Send {
        async { Ok(ParseTransformEachResult::default()) }
    }

    /// Generates documents from everything collected (a map from each
    /// document's source to its collected data), once between the two
    /// passes. They join the project: the apply pass, later transformers and
    /// rendering see them like any other document. Only called if
    /// [`Transformer::READS`] is true; none by default.
    fn conclude(
        &self,
        _collected: &Value,
        _ctx: &Context,
    ) -> impl Future<Output = PluginResult<ParseTransformAllResult>> + Send {
        async { Ok(ParseTransformAllResult::default()) }
    }

    /// Transforms one document.
    fn apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderTransformEachResult>> + Send;
}

/// Turns documents into output files.
pub trait Renderer: Send + Sync + 'static {
    /// Output formats produced, e.g. `["html"]`.
    fn formats(&self) -> Vec<String>;

    /// Whether to handle `render/transform/all`. If true,
    /// [`Renderer::render_all`] is called once after every document is
    /// rendered.
    const RENDERS_ALL: bool = false;

    /// Renders one document.
    fn render(
        &self,
        params: RenderParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderResult>> + Send;

    /// Produces output files no single document makes, such as a sitemap,
    /// from the list of rendered pages. Only called if
    /// [`Renderer::RENDERS_ALL`] is true.
    fn render_all(
        &self,
        _params: RenderTransformAllParams,
        _ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderTransformAllResult>> + Send {
        async { Ok(RenderTransformAllResult::default()) }
    }
}

/// Writes output files after every document is rendered, without
/// rendering documents itself: an inventory of the documented objects,
/// say. A plugin with output files asks for `render/transform/all` (its render
/// capability has `all` and, without a renderer, no formats).
pub trait OutputFiles: Send + Sync + 'static {
    /// Produces the files from the list of rendered pages.
    fn files(
        &self,
        params: RenderTransformAllParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderTransformAllResult>> + Send;
}

// Object-safe versions of the traits, so a Plugin can hold any of them.

trait DynOutputFiles: Send + Sync {
    fn files<'a>(
        &'a self,
        params: RenderTransformAllParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformAllResult>>;
}

impl<T: OutputFiles> DynOutputFiles for T {
    fn files<'a>(
        &'a self,
        params: RenderTransformAllParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformAllResult>> {
        Box::pin(OutputFiles::files(self, params, ctx))
    }
}

trait DynParser: Send + Sync {
    fn extensions(&self) -> Vec<String>;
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
    fn parse<'a>(
        &'a self,
        params: ParseParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseResult>> {
        Box::pin(Parser::parse(self, params, ctx))
    }
}

trait DynTransformer: Send + Sync {
    fn reads(&self) -> bool;
    // Not declared to the host until the transformer is mapped to hooks.
    #[allow(dead_code)]
    fn nodes(&self) -> Vec<String>;
    fn read<'a>(
        &'a self,
        params: ParseTransformEachParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseTransformEachResult>>;
    fn conclude<'a>(
        &'a self,
        collected: &'a Value,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseTransformAllResult>>;
    fn apply<'a>(
        &'a self,
        params: RenderTransformEachParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformEachResult>>;
}

impl<T: Transformer> DynTransformer for T {
    fn reads(&self) -> bool {
        T::READS
    }
    fn nodes(&self) -> Vec<String> {
        Transformer::nodes(self)
    }
    fn read<'a>(
        &'a self,
        params: ParseTransformEachParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseTransformEachResult>> {
        Box::pin(Transformer::read(self, params, ctx))
    }
    fn conclude<'a>(
        &'a self,
        collected: &'a Value,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<ParseTransformAllResult>> {
        Box::pin(Transformer::conclude(self, collected, ctx))
    }
    fn apply<'a>(
        &'a self,
        params: RenderTransformEachParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformEachResult>> {
        Box::pin(Transformer::apply(self, params, ctx))
    }
}

trait DynRenderer: Send + Sync {
    fn formats(&self) -> Vec<String>;
    fn renders_all(&self) -> bool;
    fn render<'a>(
        &'a self,
        params: RenderParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderResult>>;
    fn render_all<'a>(
        &'a self,
        params: RenderTransformAllParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformAllResult>>;
}

impl<T: Renderer> DynRenderer for T {
    fn formats(&self) -> Vec<String> {
        Renderer::formats(self)
    }
    fn renders_all(&self) -> bool {
        T::RENDERS_ALL
    }
    fn render<'a>(
        &'a self,
        params: RenderParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderResult>> {
        Box::pin(Renderer::render(self, params, ctx))
    }
    fn render_all<'a>(
        &'a self,
        params: RenderTransformAllParams,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<RenderTransformAllResult>> {
        Box::pin(Renderer::render_all(self, params, ctx))
    }
}

// ---------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------

/// A plugin: a name, a version, and any of a parser, a transformer and a
/// renderer.
pub struct Plugin {
    name: String,
    version: String,
    parser: Option<Box<dyn DynParser>>,
    transformer: Option<Box<dyn DynTransformer>>,
    renderer: Option<Box<dyn DynRenderer>>,
    output_files: Option<Box<dyn DynOutputFiles>>,
    max_concurrency: Option<u32>,
    cache_key: Option<CacheKey>,
    syntax: Option<SyntaxFn>,
    defines: Option<DefinesFn>,
    hooks: Vec<Registered>,
    settings: Option<SettingsFn>,
}

/// Computes a plugin's cache key from its session's setup.
type CacheKey = Box<dyn Fn(&Setup) -> Option<String> + Send + Sync>;

/// Computes the syntax a plugin declares from its session's setup.
type SyntaxFn = Box<dyn Fn(&Setup) -> Syntax + Send + Sync>;

/// Computes what a plugin defines from its session's setup.
type DefinesFn = Box<dyn Fn(&Setup) -> Defines + Send + Sync>;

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
}

impl Setup {
    /// A setup with these settings, as if a loader had read them (for
    /// tests, and plugins built without a loader).
    pub fn with_settings(params: InitializeParams, settings: Value) -> Self {
        Self {
            params,
            settings,
            config_files: Vec::new(),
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
            transformer: None,
            renderer: None,
            output_files: None,
            max_concurrency: None,
            cache_key: None,
            syntax: None,
            defines: None,
            hooks: Vec::new(),
            settings: None,
        }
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

    /// Declares the node kinds, directives and roles the plugin defines
    /// (see [`Capabilities::defines`]), computed from the session's setup
    /// so they may depend on the plugin's settings.
    pub fn defines(mut self, defines: impl Fn(&Setup) -> Defines + Send + Sync + 'static) -> Self {
        self.defines = Some(Box::new(defines));
        self
    }

    /// Adds a parser.
    pub fn parser(mut self, parser: impl Parser) -> Self {
        self.parser = Some(Box::new(parser));
        self
    }

    /// Adds a transformer.
    pub fn transformer(mut self, transformer: impl Transformer) -> Self {
        self.transformer = Some(Box::new(transformer));
        self
    }

    /// Adds a renderer.
    pub fn renderer(mut self, renderer: impl Renderer) -> Self {
        self.renderer = Some(Box::new(renderer));
        self
    }

    /// Adds output files written after rendering (see [`OutputFiles`]).
    pub fn output_files(mut self, files: impl OutputFiles) -> Self {
        self.output_files = Some(Box::new(files));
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

    /// Declares the directives and roles the plugin handles (see
    /// [`Capabilities::syntax`]), computed from the session's setup so
    /// they may depend on the plugin's settings.
    pub fn syntax(mut self, syntax: impl Fn(&Setup) -> Syntax + Send + Sync + 'static) -> Self {
        self.syntax = Some(Box::new(syntax));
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
    /// read, or if the hooks have duplicate ids or malformed names (export
    /// names, metadata keys, custom kinds).
    pub fn setup(&self, params: &InitializeParams) -> Result<Setup, String> {
        let decls = self.hook_decls(&params.config);
        for (i, decl) in decls.iter().enumerate() {
            if decls[..i].iter().any(|d| d.id == decl.id) {
                return Err(format!("two hooks have the id `{}`", decl.id));
            }
            hooks::check_decl(decl)?;
        }
        let loaded = match &self.settings {
            Some(loader) => loader(&params.config)?,
            None => config::Loaded::default(),
        };
        Ok(Setup {
            params: params.clone(),
            settings: loaded.settings,
            config_files: loaded.files,
        })
    }

    /// The plugin's name and version.
    pub fn info(&self) -> ProgramInfo {
        ProgramInfo {
            name: self.name.clone(),
            version: self.version.clone(),
        }
    }

    /// What the plugin can do in the session `initialize` starts: its
    /// capabilities, with the hooks declared for its config name, its
    /// cache key and its definitions.
    pub fn capabilities_for(&self, setup: &Setup) -> Capabilities {
        Capabilities {
            cache: self.cache_key.as_ref().and_then(|key| key(setup)),
            hooks: self.hook_decls(&setup.params.config),
            defines: self.defines_for(setup),
            ..self.capabilities()
        }
    }

    /// What the plugin can do, derived from the parts it has (without a
    /// cache key or definitions, which depend on the session, and with the
    /// hooks declared for an empty config name; see
    /// [`Plugin::capabilities_for`]).
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            parse: self.parser.as_ref().map(|p| ParseCapability {
                extensions: p.extensions(),
            }),
            render: self.renderer.as_ref().map(|r| RenderCapability {
                formats: r.formats(),
            }),
            max_concurrency: self.max_concurrency,
            cache: None,
            hooks: self.hook_decls(&ConfigInfo::default()),
            defines: Defines::default(),
        }
    }

    /// The hooks the plugin declares in a session under the config name
    /// `config.name`, in the order they were added.
    pub fn hook_decls(&self, config: &ConfigInfo) -> Vec<HookDecl> {
        self.hooks.iter().map(|hook| (hook.decl)(config)).collect()
    }

    /// What the plugin defines in the session `setup` starts.
    fn defines_for(&self, setup: &Setup) -> Defines {
        self.defines
            .as_ref()
            .map(|defines| defines(setup))
            .unwrap_or_default()
    }

    /// The hook `id` and its declaration in the session of `ctx`.
    fn find_hook(&self, id: &str, ctx: &Context) -> PluginResult<(&HookFn, HookDecl)> {
        let hook = self
            .hooks
            .iter()
            .find(|hook| hook.id == id)
            .ok_or_else(|| PluginError::new(format!("this plugin has no hook `{id}`")))?;
        Ok((&hook.run, (hook.decl)(ctx.config())))
    }

    /// Runs a document hook on one document. Fails if the plugin has no
    /// document hook with that id. An [`Inspect`] hook answers with
    /// `metadata` and `exports`, never `document`; a [`Rewrite`] hook
    /// answers with `document`.
    pub async fn hook_document(
        &self,
        params: HookDocumentParams,
        ctx: &Context,
    ) -> PluginResult<HookDocumentResult> {
        let (run, decl) = self.find_hook(&params.hook, ctx)?;
        let HookFn::Document(run) = run else {
            return Err(PluginError::new(format!(
                "the hook `{}` is a project hook",
                params.hook
            )));
        };
        let ctx = ctx.for_hook(&decl);
        run.run(params.document, &decl, &ctx).await
    }

    /// Runs a project hook. Fails if the plugin has no project hook with
    /// that id.
    pub async fn hook_project(
        &self,
        params: HookProjectParams,
        ctx: &Context,
    ) -> PluginResult<HookProjectResult> {
        let (run, decl) = self.find_hook(&params.hook, ctx)?;
        let HookFn::Project(run) = run else {
            return Err(PluginError::new(format!(
                "the hook `{}` is a document hook",
                params.hook
            )));
        };
        let ctx = ctx.for_hook(&decl);
        run.run(&decl, &ctx).await
    }

    /// Keeps an export's value for the hooks that read it (see
    /// [`Context::read`]), replacing any value delivered before under that
    /// name.
    pub async fn export(&self, params: ExportParams, ctx: &Context) -> PluginResult<()> {
        ctx.exports.deliver(params.name, params.value);
        Ok(())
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

    /// Runs the collect pass on a document. Fails if the plugin has no
    /// transformer.
    pub async fn read(
        &self,
        params: ParseTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<ParseTransformEachResult> {
        self.transformer
            .as_ref()
            .ok_or_else(|| missing("transformer"))?
            .read(params, ctx)
            .await
    }

    /// Generates documents from everything collected. Fails if the plugin
    /// has no transformer.
    pub async fn conclude(
        &self,
        collected: &Value,
        ctx: &Context,
    ) -> PluginResult<ParseTransformAllResult> {
        self.transformer
            .as_ref()
            .ok_or_else(|| missing("transformer"))?
            .conclude(collected, ctx)
            .await
    }

    /// Transforms a document. Fails if the plugin has no transformer.
    pub async fn apply(
        &self,
        params: RenderTransformEachParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformEachResult> {
        self.transformer
            .as_ref()
            .ok_or_else(|| missing("transformer"))?
            .apply(params, ctx)
            .await
    }

    /// Renders a document. Fails if the plugin has no renderer.
    pub async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
        self.renderer
            .as_ref()
            .ok_or_else(|| missing("renderer"))?
            .render(params, ctx)
            .await
    }

    /// Produces output files after rendering: the renderer's (if it
    /// renders all), then the [`OutputFiles`]'. Fails if the plugin has
    /// neither.
    pub async fn render_all(
        &self,
        params: RenderTransformAllParams,
        ctx: &Context,
    ) -> PluginResult<RenderTransformAllResult> {
        let renderer = self.renderer.as_ref().filter(|r| r.renders_all());
        let mut result = match (renderer, &self.output_files) {
            (None, None) => return Err(missing("renderer")),
            (Some(r), None) => return r.render_all(params, ctx).await,
            (None, Some(_)) => RenderTransformAllResult::default(),
            (Some(r), Some(_)) => r.render_all(params.clone(), ctx).await?,
        };
        if let Some(files) = &self.output_files {
            let more = files.files(params, ctx).await?;
            result.files.extend(more.files);
            result.diagnostics.extend(more.diagnostics);
        }
        Ok(result)
    }
}

fn missing(part: &str) -> PluginError {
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
}

/// What a plugin operation can see and do besides its params: the project
/// and site, the plugin's options, and reporting to the host.
#[derive(Clone)]
pub struct Context {
    events: Arc<dyn EventSink>,
    project: Arc<ProjectInfo>,
    site: Arc<SiteInfo>,
    config: Arc<ConfigInfo>,
    settings: Arc<Value>,
    exports: Arc<Exports>,
    /// The exports the running hook declares it reads.
    reads: Arc<[String]>,
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("project", &self.project)
            .field("site", &self.site)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl Context {
    /// A context for the session started by `initialize`.
    pub fn new(events: Arc<dyn EventSink>, setup: &Setup) -> Self {
        Self {
            events,
            project: Arc::new(setup.params.project.clone()),
            site: Arc::new(setup.params.site.clone()),
            config: Arc::new(setup.params.config.clone()),
            settings: Arc::new(setup.settings.clone()),
            exports: Arc::default(),
            reads: Arc::new([]),
        }
    }

    /// This context for running the hook `decl`: it may read the exports
    /// the hook declares.
    fn for_hook(&self, decl: &HookDecl) -> Self {
        Self {
            reads: hooks::exports_read(decl).into(),
            ..self.clone()
        }
    }

    /// The value of an export the running hook declares in its reads
    /// ([`Hook::reads_export`]): for a [`Whole<T>`], the `T`; for a
    /// [`PerDocument<T>`], a map from each document's source to its `T`.
    /// It is decoded once per handle type and kept. Fails if the hook does
    /// not declare it, if it has not been delivered, or if it does not
    /// decode as the handle's type.
    pub fn read<H: ExportHandle>(&self, handle: &H) -> PluginResult<Arc<H::Value>> {
        let name = handle.export_name();
        if !self.reads.iter().any(|r| r == name) {
            return Err(PluginError::new(format!(
                "the export `{name}` is not declared in the hook's reads (see `Hook::reads_export`)"
            )));
        }
        self.exports.read(handle)
    }

    /// The project being built: its directory, source directory and files.
    pub fn project(&self) -> &ProjectInfo {
        &self.project
    }

    /// The site the project renders to: its title and base URL.
    pub fn site(&self) -> &SiteInfo {
        &self.site
    }

    /// Where the plugin's settings are: the project's `.config/` directory
    /// and the plugin's name in the project config.
    pub fn config(&self) -> &ConfigInfo {
        &self.config
    }

    /// The plugin's settings, as its loader read them (null if none; see
    /// [`Plugin::settings`]).
    pub fn settings(&self) -> &Value {
        &self.settings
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

    /// A context for `initialize` whose events (logs, progress, notified
    /// diagnostics) are dropped.
    pub fn context(setup: &Setup) -> Context {
        Context::new(Arc::new(Discard), setup)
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

    /// Adds what `defines` declares to `syntax`, as the host resolves
    /// definitions: an override replaces the definition of the same name,
    /// otherwise the first one stays.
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

    /// Runs `plugin`'s hooks alone over `documents`, in the order they
    /// were declared, as the host would run one plugin: a document hook
    /// on each document containing a node kind it reads (or on every
    /// document if it reads none), a project hook once, and every export
    /// they write delivered back to the plugin when its writer is done.
    /// Documents generated by project hooks join the set. Hooks in
    /// [`Stage::Assemble`](lsdocs_protocol::Stage::Assemble) are skipped
    /// (they read the rendered pages). The session's setup is the one for
    /// default `initialize` params; see [`run_hooks_in`] for another.
    pub async fn run_hooks(
        plugin: &Plugin,
        documents: Vec<Document>,
    ) -> PluginResult<Vec<Document>> {
        let setup = plugin
            .setup(&InitializeParams::default())
            .map_err(PluginError::new)?;
        let run = run_hooks_in(plugin, &context(&setup), documents).await?;
        Ok(run.into_iter().map(|(document, _)| document).collect())
    }

    /// [`run_hooks`] with the context `ctx` (e.g. from [`context`] or
    /// [`context_with_parsers`]). Returns each document with the
    /// diagnostics its document hooks reported (project hooks' are
    /// dropped).
    pub async fn run_hooks_in(
        plugin: &Plugin,
        ctx: &Context,
        documents: Vec<Document>,
    ) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
        run_hooks_with(plugin, ctx, documents, true).await
    }

    /// [`run_hooks_in`]; with `filter` false, document hooks run on every
    /// document whatever node kinds it contains.
    pub(crate) async fn run_hooks_with(
        plugin: &Plugin,
        ctx: &Context,
        documents: Vec<Document>,
        filter: bool,
    ) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
        use lsdocs_protocol::{Data, Scope, Stage};
        let mut run: Vec<(Document, Vec<Diagnostic>)> =
            documents.into_iter().map(|d| (d, Vec::new())).collect();
        for decl in plugin.hook_decls(ctx.config()) {
            if decl.stage == Stage::Assemble {
                continue;
            }
            match decl.scope {
                Scope::Document => {
                    // Every export the hook declares is delivered, even if
                    // no document gave it a value.
                    let mut exports: std::collections::BTreeMap<String, serde_json::Map<_, _>> =
                        decl.writes
                            .iter()
                            .flatten()
                            .filter_map(|d| match d {
                                Data::Export(name) => Some((name.clone(), Default::default())),
                                _ => None,
                            })
                            .collect();
                    let kinds = decl.node_filter();
                    for (document, diagnostics) in &mut run {
                        if filter
                            && !kinds.is_empty()
                            && !document.descendants().any(|n| kinds.contains(&&*n.kind()))
                        {
                            continue;
                        }
                        let result = plugin
                            .hook_document(
                                HookDocumentParams {
                                    hook: decl.id.clone(),
                                    document: document.clone(),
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
                        for (name, value) in result.exports {
                            exports
                                .entry(name)
                                .or_default()
                                .insert(document.source.clone(), value);
                        }
                        diagnostics.extend(result.diagnostics);
                    }
                    for (name, values) in exports {
                        let value = Value::Object(values);
                        plugin.export(ExportParams { name, value }, ctx).await?;
                    }
                }
                Scope::Project => {
                    let result = plugin
                        .hook_project(HookProjectParams { hook: decl.id }, ctx)
                        .await?;
                    for (name, value) in result.exports {
                        plugin.export(ExportParams { name, value }, ctx).await?;
                    }
                    run.extend(result.documents.into_iter().map(|d| (d, Vec::new())));
                }
            }
        }
        Ok(run)
    }

    /// Runs `plugin`'s transformer over `documents` the way the host does:
    /// the collect pass over every document (if it collects), then the
    /// documents it generates, then the apply pass with everything
    /// collected, generated documents included. Returns each transformed
    /// document with the diagnostics its apply pass reported. Unlike the
    /// host, every document is passed, whatever node kinds it contains.
    pub async fn run_transform(
        plugin: &Plugin,
        setup: &Setup,
        documents: Vec<Document>,
    ) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
        run_transform_in(plugin, &context(setup), documents).await
    }

    /// [`run_transform`] with the context `ctx` (e.g. from
    /// [`context_with_parsers`]).
    pub async fn run_transform_in(
        plugin: &Plugin,
        ctx: &Context,
        mut documents: Vec<Document>,
    ) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
        let ctx = ctx.clone();
        let collects = plugin.transformer.as_ref().is_some_and(|t| t.reads());
        let mut collected = Value::Null;
        if collects {
            let mut data = serde_json::Map::new();
            for document in &documents {
                let result = plugin
                    .read(
                        ParseTransformEachParams {
                            document: document.clone(),
                        },
                        &ctx,
                    )
                    .await?;
                data.insert(document.source.clone(), result.data);
            }
            collected = Value::Object(data);
            let generated = plugin.conclude(&collected, &ctx).await?;
            documents.extend(generated.documents);
        }
        let mut out = Vec::with_capacity(documents.len());
        for document in documents {
            let result = plugin
                .apply(
                    RenderTransformEachParams {
                        document,
                        collected: collected.clone(),
                    },
                    &ctx,
                )
                .await?;
            out.push((result.document, result.diagnostics));
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------

/// Runs `plugin` until the host is done with it, then returns an exit code.
/// Use as the body of a plugin's `main`.
pub fn main(plugin: Plugin) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("{}: failed to start: {e}", plugin.name);
            return ExitCode::FAILURE;
        }
    };
    let name = plugin.name.clone();
    match runtime.block_on(serve(plugin)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{name}: {e}");
            ExitCode::FAILURE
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
        .notification::<notification::Initialized, _>(|(), _| {})
        .request::<request::Shutdown, _, _>(|(), _| async { Ok(()) })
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
        route!(request::Export, export);
    }
    if plugin.renderer.is_some() {
        route!(request::Render, render);
    }
    router
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    struct Inventory;

    impl OutputFiles for Inventory {
        async fn files(
            &self,
            params: RenderTransformAllParams,
            _ctx: &Context,
        ) -> PluginResult<RenderTransformAllResult> {
            Ok(RenderTransformAllResult {
                files: vec![lsdocs_protocol::OutputFile {
                    path: "objects.inv".into(),
                    output: params.pages.len().to_string().into_bytes(),
                }],
                ..RenderTransformAllResult::default()
            })
        }
    }

    #[test]
    fn output_files_alone_do_not_render() {
        let plugin = Plugin::new("x", "0").output_files(Inventory);
        assert_eq!(plugin.capabilities().render, None);
    }

    #[tokio::test]
    async fn output_files_answer_render_all() {
        let plugin = Plugin::new("x", "0").output_files(Inventory);
        let setup = testing::setup(&plugin, InitializeParams::default());
        let ctx = testing::context(&setup);
        let result = plugin
            .render_all(
                RenderTransformAllParams {
                    format: "html".into(),
                    pages: vec![Default::default(), Default::default()],
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].path, "objects.inv");
        assert_eq!(result.files[0].output, b"2");
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative_path("index.md", "guide/a.md"), "guide/a.md");
        assert_eq!(relative_path("guide/a.md", "index.md"), "../index.md");
        assert_eq!(relative_path("guide/a.md", "guide/b.md"), "b.md");
        assert_eq!(relative_path("guide/x/a.md", "ref/b.md"), "../../ref/b.md");
        assert_eq!(relative_path("a.md", "a.md"), "a.md");
    }
    use lsdocs_protocol::doctree::{Document, text};
    use lsdocs_rpc::Error;
    use std::sync::Mutex;

    struct Upper;

    impl Transformer for Upper {
        const READS: bool = true;

        fn nodes(&self) -> Vec<String> {
            vec!["text".into()]
        }

        async fn read(
            &self,
            params: ParseTransformEachParams,
            _ctx: &Context,
        ) -> PluginResult<ParseTransformEachResult> {
            Ok(ParseTransformEachResult {
                data: serde_json::json!(params.document.children.len()),
                diagnostics: vec![],
                dependencies: vec![],
            })
        }

        async fn apply(
            &self,
            params: RenderTransformEachParams,
            ctx: &Context,
        ) -> PluginResult<RenderTransformEachResult> {
            ctx.info(format!("site is {:?}", ctx.site().title)).await;
            let mut document = params.document;
            for node in &mut document.children {
                if let doctree::Node::Text(t) = node {
                    t.value = t.value.to_uppercase();
                }
            }
            Ok(RenderTransformEachResult {
                document,
                diagnostics: vec![],
                dependencies: vec![],
            })
        }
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
            .transformer(Upper)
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

    #[test]
    fn capabilities_follow_the_parts() {
        let caps = plugin().capabilities();
        assert_eq!(caps.parse.unwrap().extensions, ["txt"]);
        assert!(caps.render.is_none());
        assert_eq!(
            Plugin::new("empty", "0").capabilities(),
            Capabilities::default()
        );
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
            .apply(
                RenderTransformEachParams {
                    document: doc(),
                    collected: Value::Null,
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(result.document.children, [text("HELLO")]);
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
                    format: "html".into(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.message(), "this plugin has no renderer");
    }

    #[tokio::test]
    async fn served_over_rpc() {
        let (host_side, plugin_side) = transport::memory();
        let server = tokio::spawn(serve_on(plugin(), plugin_side));
        let (logs_tx, _logs) = tokio::sync::mpsc::unbounded_channel();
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
        host.notify::<notification::Initialized>(&()).await.unwrap();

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
                format: "html".into(),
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
            DocumentOutput, Hook, InspectDocument, PerDocument, ProjectOutput, Rewrite,
            RewriteDocument, RunProject, Whole,
        };
        use lsdocs_protocol::{
            Data, Empty, ExportParams, HookDecl, HookDocumentParams, HookProjectParams, Scope,
            Stage,
        };
        use serde_json::json;
        use std::collections::BTreeMap;

        const NAV_ENTRIES: PerDocument<String> = PerDocument::new("nav-entries");
        const NAV_TREE: Whole<Vec<String>> = Whole::new("nav-tree");

        struct Entries;

        impl InspectDocument for Entries {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                _ctx: &Context,
            ) -> PluginResult<()> {
                out.export(&NAV_ENTRIES, doc.title().unwrap_or_default())
            }
        }

        struct Tree;

        impl RunProject for Tree {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let entries = ctx.read(&NAV_ENTRIES)?;
                out.export(&NAV_TREE, entries.values().cloned().collect())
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
                let tree = ctx.read(&NAV_TREE)?;
                out.set_metadata("nav", &*tree)
            }
        }

        fn nav() -> Plugin {
            Plugin::new("transform-nav", "1.0.0")
                .hook(
                    Hook::document("entries", Stage::Decorate)
                        .reads_nodes([Kind::Section])
                        .reads_metadata(&["title"])
                        .writes_export(&NAV_ENTRIES),
                    Entries,
                )
                .hook(
                    Hook::project("tree", Stage::Decorate)
                        .reads_export(&NAV_ENTRIES)
                        .writes_export(&NAV_TREE),
                    Tree,
                )
                .hook(
                    Hook::document("apply", Stage::Decorate)
                        .reads_export(&NAV_TREE)
                        .writes_metadata(&["nav"]),
                    Apply,
                )
        }

        fn decl(id: &str, scope: Scope, reads: Vec<Data>, writes: Vec<Data>) -> HookDecl {
            HookDecl {
                id: id.into(),
                scope,
                stage: Stage::Decorate,
                reads: Some(reads),
                writes: Some(writes),
                before: vec![],
                after: vec![],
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
                        vec![Data::Export("nav-entries".into())],
                    ),
                    decl(
                        "tree",
                        Scope::Project,
                        vec![Data::Export("nav-entries".into())],
                        vec![Data::Export("nav-tree".into())],
                    ),
                    decl(
                        "apply",
                        Scope::Document,
                        vec![Data::Export("nav-tree".into())],
                        vec![Data::Metadata("nav".into())],
                    ),
                ]
            );
        }

        #[test]
        fn builder_defaults_and_ordering() {
            let undeclared = Hook::project("p", Stage::Resolve).decl();
            assert_eq!(undeclared.reads, None);
            assert_eq!(undeclared.writes, None);
            let inspect = Hook::document("d", Stage::Resolve).decl();
            assert_eq!(inspect.reads, None);
            assert_eq!(inspect.writes, Some(vec![]));
            let rewrite: Hook<Rewrite> = Hook::document("r", Stage::Structure)
                .reads_any()
                .reads_custom(&["mermaid"])
                .writes_nodes([Kind::Heading, Kind::Text])
                .writes_custom(&["mermaid"])
                .before("other/*")
                .after("toc/apply");
            let rewrite = rewrite.decl();
            assert_eq!(
                rewrite.reads,
                Some(vec![
                    Data::Any(Empty {}),
                    Data::Node("custom:mermaid".into())
                ])
            );
            assert_eq!(
                rewrite.writes,
                Some(vec![
                    Data::Node("heading".into()),
                    Data::Node("text".into()),
                    Data::Node("custom:mermaid".into())
                ])
            );
            assert_eq!(rewrite.before, ["other/*"]);
            assert_eq!(rewrite.after, ["toc/apply"]);
            let generator = Hook::project("g", Stage::Structure)
                .writes_documents()
                .decl();
            assert_eq!(generator.writes, Some(vec![Data::Documents(Empty {})]));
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
                Hook::document("toc", Stage::Decorate)
                    .reads_nodes([Kind::Heading])
                    .writes_metadata(&["toc", "toc-old"]),
                Toc(key),
            )
        }

        fn ctx_for(plugin: &Plugin) -> Context {
            testing::context(&testing::setup(plugin, InitializeParams::default()))
        }

        fn run_doc(hook: &str) -> HookDocumentParams {
            HookDocumentParams {
                hook: hook.into(),
                document: doc(),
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
                Hook::document("shout", Stage::Decorate).writes_nodes([Kind::Text]),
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
        async fn undeclared_exports_are_errors() {
            struct Sneaky;
            impl InspectDocument for Sneaky {
                async fn run(
                    &self,
                    _doc: &Document,
                    out: &mut DocumentOutput,
                    ctx: &Context,
                ) -> PluginResult<()> {
                    let read = ctx.read(&NAV_TREE).map(|_| ()).unwrap_err();
                    assert!(read.message().contains("nav-tree"), "{read}");
                    out.export(&NAV_ENTRIES, "x".into())
                }
            }
            let plugin = Plugin::new("x", "0").hook(Hook::document("s", Stage::Decorate), Sneaky);
            let err = plugin
                .hook_document(run_doc("s"), &ctx_for(&plugin))
                .await
                .unwrap_err();
            assert!(err.message().contains("nav-entries"), "{err}");
        }

        const COUNTS: PerDocument<u32> = PerDocument::new("counts");
        const SUMMARY: Whole<String> = Whole::new("summary");

        struct Count;

        impl InspectDocument for Count {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                _ctx: &Context,
            ) -> PluginResult<()> {
                out.export(&COUNTS, doc.children.len() as u32)
            }
        }

        #[derive(Default)]
        struct Sum(Arc<Mutex<Option<BTreeMap<String, u32>>>>);

        impl RunProject for Sum {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let counts = ctx.read(&COUNTS)?;
                *self.0.lock().unwrap() = Some((*counts).clone());
                out.export(&SUMMARY, serde_json::to_string(&*counts)?)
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
                let summary = ctx.read(&SUMMARY)?;
                out.set_metadata("summary", &*summary)
            }
        }

        #[tokio::test]
        async fn typed_exports_round_trip() {
            let seen = Arc::<Mutex<_>>::default();
            let plugin = Plugin::new("count", "1.0.0")
                .hook(
                    Hook::document("count", Stage::Resolve).writes_export(&COUNTS),
                    Count,
                )
                .hook(
                    Hook::project("sum", Stage::Resolve)
                        .reads_export(&COUNTS)
                        .writes_export(&SUMMARY),
                    Sum(seen.clone()),
                )
                .hook(
                    Hook::document("show", Stage::Resolve)
                        .reads_export(&SUMMARY)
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
        async fn another_type_reads_the_same_export() {
            const AS_JSON: Whole<Value> = Whole::new("nav-tree");
            struct Raw;
            impl InspectDocument for Raw {
                async fn run(
                    &self,
                    _doc: &Document,
                    out: &mut DocumentOutput,
                    ctx: &Context,
                ) -> PluginResult<()> {
                    let typed = ctx.read(&NAV_TREE)?;
                    let raw = ctx.read(&AS_JSON)?;
                    assert_eq!(*typed, ["A", "B"]);
                    out.set_metadata("raw", &*raw)
                }
            }
            let reader = Plugin::new("reader", "1.0.0").hook(
                Hook::document("raw", Stage::Decorate)
                    .reads_export(&AS_JSON)
                    .reads_export(&NAV_TREE)
                    .writes_metadata(&["raw"]),
                Raw,
            );
            let ctx = ctx_for(&reader);
            reader
                .export(
                    ExportParams {
                        name: "nav-tree".into(),
                        value: json!(["A", "B"]),
                    },
                    &ctx,
                )
                .await
                .unwrap();
            let result = reader.hook_document(run_doc("raw"), &ctx).await.unwrap();
            assert_eq!(result.metadata.unwrap()["raw"], json!(["A", "B"]));
        }

        #[tokio::test]
        async fn project_hooks_answer_with_exports_and_documents() {
            struct Gen;
            impl RunProject for Gen {
                async fn run(&self, out: &mut ProjectOutput, _ctx: &Context) -> PluginResult<()> {
                    out.export(&NAV_TREE, vec!["A".into()])?;
                    out.document(Document::new("gen.md"));
                    out.file(lsdocs_protocol::OutputFile {
                        path: "x.txt".into(),
                        output: b"x".to_vec(),
                    });
                    Ok(())
                }
            }
            let plugin = Plugin::new("gen", "1.0.0").hook(
                Hook::project("gen", Stage::Structure)
                    .writes_export(&NAV_TREE)
                    .writes_documents(),
                Gen,
            );
            let result = plugin
                .hook_project(HookProjectParams { hook: "gen".into() }, &ctx_for(&plugin))
                .await
                .unwrap();
            assert_eq!(result.exports["nav-tree"], json!(["A"]));
            assert_eq!(result.documents[0].source, "gen.md");
            assert_eq!(result.files[0].path, "x.txt");

            let undeclared = Plugin::new("gen", "1.0.0").hook(
                Hook::project("gen", Stage::Structure).writes_export(&NAV_TREE),
                Gen,
            );
            let err = undeclared
                .hook_project(
                    HookProjectParams { hook: "gen".into() },
                    &ctx_for(&undeclared),
                )
                .await
                .unwrap_err();
            assert!(err.message().contains("documents"), "{err}");
        }

        #[test]
        fn bad_names_fail_setup() {
            let plugin = Plugin::new("x", "0").hook(
                Hook::project("p", Stage::Resolve).writes_export(&Whole::<u8>::new("a b")),
                Tree,
            );
            let err = plugin.setup(&InitializeParams::default()).unwrap_err();
            assert!(err.contains("a b"), "{err}");
            let plugin = Plugin::new("x", "0").hook(
                Hook::document("d", Stage::Resolve).writes_metadata(&[""]),
                Toc("toc"),
            );
            assert!(plugin.setup(&InitializeParams::default()).is_err());
        }

        #[test]
        fn duplicate_hook_ids_fail_setup() {
            let plugin = toc("toc").hook(Hook::document("toc", Stage::Resolve), Entries);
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
                .hook_project(HookProjectParams { hook: "toc".into() }, &ctx)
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
            host.notify::<notification::Initialized>(&()).await.unwrap();

            let result = host
                .request::<request::HookDocument>(&run_doc("toc"))
                .await
                .unwrap();
            assert_eq!(result.metadata.unwrap()["toc"], json!(["a.txt"]));
            host.request::<request::Export>(&ExportParams {
                name: "nav-tree".into(),
                value: json!([]),
            })
            .await
            .unwrap();
            let unknown = host
                .request::<request::HookProject>(&HookProjectParams { hook: "x".into() })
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
    }
}

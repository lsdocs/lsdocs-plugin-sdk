//! The transform API of protocol 1.0-rc.1, kept so existing plugins build
//! and run unchanged: [`Transformer`], [`OutputFiles`],
//! [`Renderer::RENDERS_ALL`] / [`Renderer::render_all`] and
//! [`Plugin::syntax`]. Deprecated: declare hooks instead (see
//! [`crate::hooks`]). This module is removed once no first-party plugin
//! uses it.
//!
//! Each legacy part becomes hooks and definitions, as the protocol's
//! migration table says (all of them in stage `resolve` but `files`):
//!
//! | Legacy | Becomes |
//! |---|---|
//! | [`Transformer::read`] | document hook `read`: reads `any` and the transformer's [`Transformer::nodes`], writes `any`; exports what it collects as `<config name>.collected` |
//! | [`Transformer::conclude`] | project hook `conclude`: reads `any` and that export, writes `any` |
//! | [`Transformer::apply`] | document hook `apply`: reads `any`, the nodes (and the export if [`Transformer::READS`]), writes `any` |
//! | [`Renderer::render_all`], [`OutputFiles`] | project hook `files` in stage `assemble`: reads the `pages` export, writes nothing |
//! | [`Plugin::syntax`] | `defines.directives` / `defines.roles`, not overrides |
//!
//! `read` and `conclude` are only declared for a transformer that reads.
//! Every legacy hook reads and writes `any`, so the host runs them in
//! config order, as it ran transforms.
//!
//! [`Renderer::RENDERS_ALL`]: crate::Renderer::RENDERS_ALL
//! [`Renderer::render_all`]: crate::Renderer::render_all

#![allow(deprecated)]

use std::future::Future;

use lsdocs_protocol::doctree::{Document, Value};
use lsdocs_protocol::{
    ConfigInfo, Data, Defines, Definition, Diagnostic, Empty, HookDecl, HookDocumentResult,
    HookProjectResult, ParseTransformAllResult, ParseTransformEachParams, ParseTransformEachResult,
    RenderTransformAllParams, RenderTransformAllResult, RenderTransformEachParams,
    RenderTransformEachResult, RenderedPage, Scope, Stage, Syntax,
};

use serde::Deserialize;

use crate::hooks::{HookFn, Registered};
use crate::{BoxFuture, Context, Plugin, PluginError, PluginResult, Setup, missing, testing};

/// Rewrites documents, optionally using data collected from every document
/// first. Runs as the hooks `read`, `conclude` and `apply` (see the
/// [module docs](self)).
#[deprecated(note = "declare hooks instead; see the hooks module")]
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

/// Writes output files after every document is rendered, without
/// rendering documents itself: an inventory of the documented objects,
/// say. Runs as the hook `files` (see the [module docs](self)).
#[deprecated(note = "declare hooks instead; see the hooks module")]
pub trait OutputFiles: Send + Sync + 'static {
    /// Produces the files from the list of rendered pages.
    fn files(
        &self,
        params: RenderTransformAllParams,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<RenderTransformAllResult>> + Send;
}

// Object-safe versions of the traits, so a Plugin can hold them.

pub(crate) trait DynOutputFiles: Send + Sync {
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

pub(crate) trait DynTransformer: Send + Sync {
    fn reads(&self) -> bool;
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

// ---------------------------------------------------------------------------
// Legacy parts as hooks
// ---------------------------------------------------------------------------

/// A legacy part's hook; the plugin runs it with its legacy parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Read,
    Conclude,
    Apply,
    Files,
}

impl Part {
    fn id(self) -> &'static str {
        match self {
            Part::Read => "read",
            Part::Conclude => "conclude",
            Part::Apply => "apply",
            Part::Files => "files",
        }
    }
}

/// The export a legacy transformer's `read` hook writes:
/// `<config name>.collected`, with every character of the config name
/// that an export name cannot have (any but ASCII letters, digits, `.`,
/// `_` and `-`) replaced by `_`, since config names may be any string.
fn collected_export(config: &ConfigInfo) -> String {
    let name: String = config
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{name}.collected")
}

/// The host's export of rendered pages.
const PAGES: &str = "pages";

fn any() -> Data {
    Data::Any(Empty {})
}

/// The declaration of `part`, for a transformer that reads `nodes` and
/// collects if `reads`.
fn decl(part: Part, nodes: &[String], reads: bool, config: &ConfigInfo) -> HookDecl {
    let export = || Data::Export(collected_export(config));
    let nodes = || nodes.iter().map(|n| Data::Node(n.clone()));
    let (scope, stage, reads, writes) = match part {
        Part::Read => (
            Scope::Document,
            Stage::Resolve,
            std::iter::once(any()).chain(nodes()).collect(),
            vec![any()],
        ),
        Part::Conclude => (
            Scope::Project,
            Stage::Resolve,
            vec![any(), export()],
            vec![any()],
        ),
        Part::Apply => (
            Scope::Document,
            Stage::Resolve,
            std::iter::once(any())
                .chain(nodes())
                .chain(reads.then(export))
                .collect(),
            vec![any()],
        ),
        Part::Files => (
            Scope::Project,
            Stage::Assemble,
            vec![Data::Export(PAGES.into())],
            vec![],
        ),
    };
    HookDecl {
        id: part.id().into(),
        scope,
        stage,
        reads: Some(reads),
        writes: Some(writes),
        before: Vec::new(),
        after: Vec::new(),
    }
}

fn registered(part: Part, nodes: Vec<String>, reads: bool) -> Registered {
    Registered {
        id: part.id().into(),
        decl: Box::new(move |config| decl(part, &nodes, reads, config)),
        run: HookFn::Legacy(part),
    }
}

/// Maps legacy syntax to definitions, none of them overrides.
pub(crate) fn syntax_defines(syntax: Syntax) -> Defines {
    Defines {
        nodes: Vec::new(),
        directives: syntax
            .directives
            .into_iter()
            .map(|syntax| Definition {
                syntax,
                is_override: false,
            })
            .collect(),
        roles: syntax
            .roles
            .into_iter()
            .map(|syntax| Definition {
                syntax,
                is_override: false,
            })
            .collect(),
    }
}

impl Plugin {
    /// Adds a transformer, run as the hooks `read`, `conclude` and `apply`
    /// (see [`legacy`](self)). Replaces any transformer added before.
    pub fn transformer(mut self, transformer: impl Transformer) -> Self {
        let parts = [Part::Read, Part::Conclude, Part::Apply];
        self.hooks
            .retain(|h| !matches!(h.run, HookFn::Legacy(p) if parts.contains(&p)));
        let transformer: Box<dyn DynTransformer> = Box::new(transformer);
        let (nodes, reads) = (transformer.nodes(), transformer.reads());
        let parts: &[Part] = if reads { &parts } else { &[Part::Apply] };
        for &part in parts {
            self.hooks.push(registered(part, nodes.clone(), reads));
        }
        self.transformer = Some(transformer);
        self
    }

    /// Adds output files written after rendering (see [`OutputFiles`]), run
    /// as the hook `files`.
    pub fn output_files(mut self, files: impl OutputFiles) -> Self {
        self.output_files = Some(Box::new(files));
        self.sync_files_hook();
        self
    }

    /// Declares the directives and roles the plugin handles, computed from
    /// the session's setup so they may depend on the plugin's settings.
    /// They are declared as definitions ([`Plugin::defines`]), none of
    /// them an override.
    pub fn syntax(mut self, syntax: impl Fn(&Setup) -> Syntax + Send + Sync + 'static) -> Self {
        self.syntax = Some(Box::new(syntax));
        self
    }

    /// Declares the hook `files` if the renderer renders all or there are
    /// output files, and not otherwise.
    pub(crate) fn sync_files_hook(&mut self) {
        let wanted =
            self.renderer.as_ref().is_some_and(|r| r.renders_all()) || self.output_files.is_some();
        let present = self
            .hooks
            .iter()
            .any(|h| matches!(h.run, HookFn::Legacy(Part::Files)));
        if wanted && !present {
            self.hooks.push(registered(Part::Files, Vec::new(), false));
        } else if !wanted && present {
            self.hooks
                .retain(|h| !matches!(h.run, HookFn::Legacy(Part::Files)));
        }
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

    /// Runs a legacy document hook (`ctx` is the hook's).
    pub(crate) async fn legacy_document(
        &self,
        part: Part,
        document: Document,
        ctx: &Context,
    ) -> PluginResult<HookDocumentResult> {
        match part {
            Part::Read => {
                let result = self
                    .read(ParseTransformEachParams { document }, ctx)
                    .await?;
                Ok(HookDocumentResult {
                    exports: [(collected_export(ctx.config()), result.data)].into(),
                    diagnostics: result.diagnostics,
                    dependencies: result.dependencies,
                    ..HookDocumentResult::default()
                })
            }
            Part::Apply => {
                let collected = if self.transformer.as_ref().is_some_and(|t| t.reads()) {
                    ctx.exports
                        .raw(&collected_export(ctx.config()))
                        .map(|v| (*v).clone())
                        .unwrap_or_else(|| Value::Object(Default::default()))
                } else {
                    Value::Null
                };
                let result = self
                    .apply(
                        RenderTransformEachParams {
                            document,
                            collected,
                        },
                        ctx,
                    )
                    .await?;
                Ok(HookDocumentResult {
                    document: Some(result.document),
                    diagnostics: result.diagnostics,
                    dependencies: result.dependencies,
                    ..HookDocumentResult::default()
                })
            }
            Part::Conclude | Part::Files => Err(project_hook(part)),
        }
    }

    /// Runs a legacy project hook (`ctx` is the hook's).
    pub(crate) async fn legacy_project(
        &self,
        part: Part,
        ctx: &Context,
    ) -> PluginResult<HookProjectResult> {
        match part {
            Part::Conclude => {
                let collected = ctx
                    .exports
                    .raw(&collected_export(ctx.config()))
                    .map(|v| (*v).clone())
                    .unwrap_or_else(|| Value::Object(Default::default()));
                let result = self.conclude(&collected, ctx).await?;
                Ok(HookProjectResult {
                    documents: result.documents,
                    diagnostics: result.diagnostics,
                    dependencies: result.dependencies,
                    ..HookProjectResult::default()
                })
            }
            Part::Files => {
                let pages = ctx.exports.raw(PAGES).ok_or_else(|| {
                    PluginError::new(format!("the export `{PAGES}` has not been delivered"))
                })?;
                let pages = Vec::<RenderedPage>::deserialize(&*pages).map_err(|e| {
                    PluginError::new(format!("cannot decode the export `{PAGES}`: {e}"))
                })?;
                // The pages do not say their format: the renderer's first,
                // as the host renders in it; without one, the extension of
                // the first page's path; else HTML.
                let format = self
                    .renderer
                    .as_ref()
                    .and_then(|r| r.formats().into_iter().next())
                    .or_else(|| pages.first().and_then(|p| extension(&p.path)))
                    .unwrap_or_else(|| "html".into());
                let result = self
                    .render_all(RenderTransformAllParams { format, pages }, ctx)
                    .await?;
                Ok(HookProjectResult {
                    files: result.files,
                    diagnostics: result.diagnostics,
                    ..HookProjectResult::default()
                })
            }
            Part::Read | Part::Apply => Err(PluginError::new(format!(
                "the hook `{}` is a document hook",
                part.id()
            ))),
        }
    }
}

/// The extension of the last segment of `path`, if it has one.
fn extension(path: &str) -> Option<String> {
    let file = path.rsplit('/').next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext.to_owned()),
        _ => None,
    }
}

fn project_hook(part: Part) -> PluginError {
    PluginError::new(format!("the hook `{}` is a project hook", part.id()))
}

/// Runs `plugin`'s hooks over `documents` with [`testing::run_hooks_in`],
/// for a plugin with a transformer: the collect pass over every document
/// (if it collects), then the documents it generates, then the apply pass
/// with everything collected, generated documents included. Returns each
/// transformed document with the diagnostics its hooks reported. Unlike
/// the host, every document is passed, whatever node kinds it contains.
pub async fn run_transform(
    plugin: &Plugin,
    setup: &Setup,
    documents: Vec<Document>,
) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
    run_transform_in(plugin, &testing::context(setup), documents).await
}

/// [`run_transform`] with the context `ctx` (e.g. from
/// [`testing::context_with_parsers`]).
pub async fn run_transform_in(
    plugin: &Plugin,
    ctx: &Context,
    documents: Vec<Document>,
) -> PluginResult<Vec<(Document, Vec<Diagnostic>)>> {
    testing::run_hooks_with(plugin, ctx, documents, false).await
}

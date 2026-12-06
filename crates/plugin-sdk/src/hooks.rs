//! Hooks: what a plugin does to the documents between parsing and
//! rendering, declared by what it reads and writes.
//!
//! A hook is declared with a [`Hook`] builder and run by a handler struct.
//! The builder's state says what the handler may change, and so which
//! handler trait it implements:
//!
//! | Builder | Handler | Answers with |
//! |---|---|---|
//! | [`Hook::document`] writing no node kind: [`Hook<Inspect>`] | [`InspectDocument`] | a metadata patch and export values |
//! | [`Hook::document`] after `writes_nodes` / `writes_custom` / `writes_any`: [`Hook<Rewrite>`] | [`RewriteDocument`] | the changed document |
//! | [`Hook::project`]: [`Hook<Project>`] | [`RunProject`] | exports, documents, files |
//!
//! Exports are typed handles, local to a plugin: [`PerDocument<T>`] for
//! one value per document (read back as a map from document source to
//! value), [`Whole<T>`] for one value written by a project hook. Another
//! plugin reading the same export declares its own handle, with its own
//! type, under the same name.
//!
//! ```
//! use lsdocs_plugin_sdk::hooks::{
//!     DocumentOutput, Hook, InspectDocument, PerDocument, ProjectOutput, RunProject, Whole,
//! };
//! use lsdocs_plugin_sdk::doctree::Document;
//! use lsdocs_plugin_sdk::protocol::Stage;
//! use lsdocs_plugin_sdk::{Context, Kind, Plugin, PluginResult};
//!
//! const NAV_ENTRIES: PerDocument<String> = PerDocument::new("nav-entries");
//! const NAV_TREE: Whole<Vec<String>> = Whole::new("nav-tree");
//!
//! struct Entries;
//!
//! impl InspectDocument for Entries {
//!     async fn run(&self, doc: &Document, out: &mut DocumentOutput, _ctx: &Context) -> PluginResult<()> {
//!         out.export(&NAV_ENTRIES, doc.title().unwrap_or_default())
//!     }
//! }
//!
//! struct Tree;
//!
//! impl RunProject for Tree {
//!     async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
//!         let entries = ctx.read(&NAV_ENTRIES)?;
//!         out.export(&NAV_TREE, entries.values().cloned().collect())
//!     }
//! }
//!
//! struct Apply;
//!
//! impl InspectDocument for Apply {
//!     async fn run(&self, _doc: &Document, out: &mut DocumentOutput, ctx: &Context) -> PluginResult<()> {
//!         out.set_metadata("nav", &*ctx.read(&NAV_TREE)?)
//!     }
//! }
//!
//! let plugin = Plugin::new("transform-nav", "1.0.0")
//!     .hook(
//!         Hook::document("entries", Stage::Decorate)
//!             .reads_nodes([Kind::Section])
//!             .reads_metadata(&["title"])
//!             .writes_export(&NAV_ENTRIES),
//!         Entries,
//!     )
//!     .hook(
//!         Hook::project("tree", Stage::Decorate)
//!             .reads_export(&NAV_ENTRIES)
//!             .writes_export(&NAV_TREE),
//!         Tree,
//!     )
//!     .hook(
//!         Hook::document("apply", Stage::Decorate)
//!             .reads_export(&NAV_TREE)
//!             .writes_metadata(&["nav"]),
//!         Apply,
//!     );
//! # let _ = plugin;
//! ```
//!
//! A handler that does not match its hook's declaration does not compile:
//! a document rewriter needs a hook that writes node kinds,
//!
//! ```compile_fail
//! use lsdocs_plugin_sdk::hooks::{DocumentOutput, Hook, Rewrite, RewriteDocument};
//! use lsdocs_plugin_sdk::doctree::Document;
//! use lsdocs_plugin_sdk::protocol::Stage;
//! use lsdocs_plugin_sdk::{Context, Plugin, PluginResult};
//!
//! struct Shout;
//!
//! impl RewriteDocument for Shout {
//!     async fn run(&self, _doc: &mut Document, _out: &mut DocumentOutput<Rewrite>, _ctx: &Context) -> PluginResult<()> {
//!         Ok(())
//!     }
//! }
//!
//! // `Hook::document` alone is a `Hook<Inspect>`: no node kind is written.
//! let _ = Plugin::new("shout", "1.0.0").hook(Hook::document("shout", Stage::Decorate), Shout);
//! ```
//!
//! and a document hook exports one value per document, never a whole
//! export:
//!
//! ```compile_fail
//! use lsdocs_plugin_sdk::hooks::{DocumentOutput, InspectDocument, Whole};
//! use lsdocs_plugin_sdk::doctree::Document;
//! use lsdocs_plugin_sdk::{Context, PluginResult};
//!
//! const NAV_TREE: Whole<Vec<String>> = Whole::new("nav-tree");
//!
//! struct Entries;
//!
//! impl InspectDocument for Entries {
//!     async fn run(&self, _doc: &Document, out: &mut DocumentOutput, _ctx: &Context) -> PluginResult<()> {
//!         out.export(&NAV_TREE, vec![])
//!     }
//! }
//! ```

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_protocol::doctree::{Document, Metadata, Value};
use lsdocs_protocol::{
    Data, Diagnostic, Empty, HookDecl, HookDocumentResult, HookProjectResult, OutputFile, Scope,
    Stage,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{BoxFuture, Context, PluginError, PluginResult};

/// A core node kind of the document tree.
///
/// Declarations name kinds with this instead of strings, so a typo is a
/// compile error. [`Kind::name`] is the `type` string of the kind's nodes
/// (and [`lsdocs_protocol::doctree::Node::kind`]). Plugin-defined
/// (`custom:<kind>`) nodes are not covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// The `section` node.
    Section,
    /// The `heading` node.
    Heading,
    /// The `paragraph` node.
    Paragraph,
    /// The `list` node.
    List,
    /// The `list_item` node.
    ListItem,
    /// The `block_quote` node.
    BlockQuote,
    /// The `code_block` node.
    CodeBlock,
    /// The `table` node.
    Table,
    /// The `table_row` node.
    TableRow,
    /// The `table_cell` node.
    TableCell,
    /// The `thematic_break` node.
    ThematicBreak,
    /// The `raw` node.
    Raw,
    /// The `text` node.
    Text,
    /// The `emphasis` node.
    Emphasis,
    /// The `strong` node.
    Strong,
    /// The `inline_code` node.
    InlineCode,
    /// The `link` node.
    Link,
    /// The `image` node.
    Image,
    /// The `line_break` node.
    LineBreak,
    /// The `admonition` node.
    Admonition,
    /// The `definition_list` node.
    DefinitionList,
    /// The `definition_term` node.
    DefinitionTerm,
    /// The `definition_description` node.
    DefinitionDescription,
    /// The `footnote_reference` node.
    FootnoteReference,
    /// The `footnote_definition` node.
    FootnoteDefinition,
    /// The `math` node.
    Math,
    /// The `figure` node.
    Figure,
    /// The `caption` node.
    Caption,
    /// The `anchor` node.
    Anchor,
    /// The `pending_reference` node.
    PendingReference,
    /// The `object_target` node.
    ObjectTarget,
}

impl Kind {
    /// Every kind, in the order of the document tree's `Node` enum.
    pub const ALL: &'static [Kind] = &[
        Kind::Section,
        Kind::Heading,
        Kind::Paragraph,
        Kind::List,
        Kind::ListItem,
        Kind::BlockQuote,
        Kind::CodeBlock,
        Kind::Table,
        Kind::TableRow,
        Kind::TableCell,
        Kind::ThematicBreak,
        Kind::Raw,
        Kind::Text,
        Kind::Emphasis,
        Kind::Strong,
        Kind::InlineCode,
        Kind::Link,
        Kind::Image,
        Kind::LineBreak,
        Kind::Admonition,
        Kind::DefinitionList,
        Kind::DefinitionTerm,
        Kind::DefinitionDescription,
        Kind::FootnoteReference,
        Kind::FootnoteDefinition,
        Kind::Math,
        Kind::Figure,
        Kind::Caption,
        Kind::Anchor,
        Kind::PendingReference,
        Kind::ObjectTarget,
    ];

    /// The `type` string of this kind's nodes, e.g. `"list_item"`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Section => "section",
            Kind::Heading => "heading",
            Kind::Paragraph => "paragraph",
            Kind::List => "list",
            Kind::ListItem => "list_item",
            Kind::BlockQuote => "block_quote",
            Kind::CodeBlock => "code_block",
            Kind::Table => "table",
            Kind::TableRow => "table_row",
            Kind::TableCell => "table_cell",
            Kind::ThematicBreak => "thematic_break",
            Kind::Raw => "raw",
            Kind::Text => "text",
            Kind::Emphasis => "emphasis",
            Kind::Strong => "strong",
            Kind::InlineCode => "inline_code",
            Kind::Link => "link",
            Kind::Image => "image",
            Kind::LineBreak => "line_break",
            Kind::Admonition => "admonition",
            Kind::DefinitionList => "definition_list",
            Kind::DefinitionTerm => "definition_term",
            Kind::DefinitionDescription => "definition_description",
            Kind::FootnoteReference => "footnote_reference",
            Kind::FootnoteDefinition => "footnote_definition",
            Kind::Math => "math",
            Kind::Figure => "figure",
            Kind::Caption => "caption",
            Kind::Anchor => "anchor",
            Kind::PendingReference => "pending_reference",
            Kind::ObjectTarget => "object_target",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

// ---------------------------------------------------------------------------
// Export handles
// ---------------------------------------------------------------------------

/// An export written by document hooks: one `T` per document. Readers get
/// a map from each document's source to its value.
///
/// The name is checked when the session starts ([`crate::Plugin::setup`]).
pub struct PerDocument<T> {
    name: &'static str,
    _type: PhantomData<fn() -> T>,
}

/// An export written by one project hook: one `T` for the project.
///
/// The name is checked when the session starts ([`crate::Plugin::setup`]).
pub struct Whole<T> {
    name: &'static str,
    _type: PhantomData<fn() -> T>,
}

macro_rules! handle_impls {
    ($handle:ident) => {
        impl<T> $handle<T> {
            /// A handle for the export `name`: non-empty, ASCII letters,
            /// digits, `-`, `_` and `.`.
            pub const fn new(name: &'static str) -> Self {
                Self {
                    name,
                    _type: PhantomData,
                }
            }

            /// The export's name.
            pub const fn name(&self) -> &'static str {
                self.name
            }
        }

        impl<T> Clone for $handle<T> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<T> Copy for $handle<T> {}

        impl<T> fmt::Debug for $handle<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($handle))
                    .field(&self.name)
                    .finish()
            }
        }
    };
}

handle_impls!(PerDocument);
handle_impls!(Whole);

mod sealed {
    pub trait Sealed {}
    impl<T> Sealed for super::PerDocument<T> {}
    impl<T> Sealed for super::Whole<T> {}
}

/// A typed export handle: [`PerDocument`] or [`Whole`].
pub trait ExportHandle: sealed::Sealed {
    /// What a reader gets: `T` for a [`Whole<T>`], a map from document
    /// source to `T` for a [`PerDocument<T>`].
    type Value: Send + Sync + 'static;

    /// The export's name.
    fn export_name(&self) -> &'static str;

    /// Decodes the delivered value.
    fn decode(&self, value: &Value) -> PluginResult<Self::Value>;
}

fn decode_as<T: DeserializeOwned>(name: &str, value: &Value) -> PluginResult<T> {
    T::deserialize(value)
        .map_err(|e| PluginError::new(format!("cannot decode the export `{name}`: {e}")))
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> ExportHandle for PerDocument<T> {
    type Value = BTreeMap<String, T>;

    fn export_name(&self) -> &'static str {
        self.name
    }

    fn decode(&self, value: &Value) -> PluginResult<Self::Value> {
        decode_as(self.name, value)
    }
}

impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> ExportHandle for Whole<T> {
    type Value = T;

    fn export_name(&self) -> &'static str {
        self.name
    }

    fn decode(&self, value: &Value) -> PluginResult<Self::Value> {
        decode_as(self.name, value)
    }
}

/// Export values delivered to one plugin (by `export` requests, or by its
/// own hooks in [`crate::testing::run_hooks`]), shared by its contexts.
#[derive(Default)]
pub(crate) struct Exports {
    values: Mutex<HashMap<String, Arc<Value>>>,
    decoded: Mutex<HashMap<(String, TypeId), Arc<dyn Any + Send + Sync>>>,
}

impl Exports {
    /// Keeps `value` as the export `name`, replacing what was there.
    pub(crate) fn deliver(&self, name: String, value: Value) {
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        decoded.retain(|(n, _), _| *n != name);
        self.values
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name, Arc::new(value));
    }

    /// The export `name` as delivered.
    pub(crate) fn raw(&self, name: &str) -> Option<Arc<Value>> {
        self.values
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// The export `handle` names, decoded once per type.
    pub(crate) fn read<H: ExportHandle>(&self, handle: &H) -> PluginResult<Arc<H::Value>> {
        let name = handle.export_name();
        let key = (name.to_owned(), TypeId::of::<H::Value>());
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = decoded.get(&key) {
            return Arc::clone(value)
                .downcast::<H::Value>()
                .map_err(|_| PluginError::new(format!("the export `{name}` has another type")));
        }
        let raw = self.raw(name).ok_or_else(|| {
            PluginError::new(format!("the export `{name}` has not been delivered"))
        })?;
        let value = Arc::new(handle.decode(&raw)?);
        decoded.insert(key, value.clone());
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------

/// [`Hook`] state: a document hook that writes no node kind. Its handler
/// is an [`InspectDocument`], which answers with metadata and exports.
#[derive(Debug)]
pub enum Inspect {}

/// [`Hook`] state: a document hook that writes node kinds (or anything).
/// Its handler is a [`RewriteDocument`], which answers with the document.
#[derive(Debug)]
pub enum Rewrite {}

/// [`Hook`] state: a project hook. Its handler is a [`RunProject`].
#[derive(Debug)]
pub enum Project {}

/// A hook declaration. The state `S` ([`Inspect`], [`Rewrite`] or
/// [`Project`]) says what the hook may change, and so which handler it
/// takes in [`crate::Plugin::hook`].
///
/// A hook that calls no `reads_*` method reads anything (`reads` is
/// omitted); one that calls no `writes_*` method writes anything, except a
/// [`Hook<Inspect>`], which then writes nothing.
pub struct Hook<S> {
    decl: HookDecl,
    _state: PhantomData<fn() -> S>,
}

impl<S> fmt::Debug for Hook<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Hook").field(&self.decl).finish()
    }
}

impl<S> Clone for Hook<S> {
    fn clone(&self) -> Self {
        Self {
            decl: self.decl.clone(),
            _state: PhantomData,
        }
    }
}

fn custom(kind: &str) -> Data {
    Data::Node(format!("custom:{kind}"))
}

impl Hook<Inspect> {
    /// A hook run once per document, in `stage`. `id` is unique within the
    /// plugin.
    pub fn document(id: &str, stage: Stage) -> Self {
        Hook::new(id, Scope::Document, stage, Some(Vec::new()))
    }

    /// Writes these node kinds: the handler rewrites the document.
    pub fn writes_nodes(self, kinds: impl IntoIterator<Item = Kind>) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_nodes(kinds)
    }

    /// Writes these plugin-defined kinds (`custom:<kind>`): the handler
    /// rewrites the document.
    pub fn writes_custom(self, kinds: &[&str]) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_custom(kinds)
    }

    /// Writes anything but exports: the handler rewrites the document. An
    /// export is written only by naming it (`writes_export`).
    pub fn writes_any(self) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_any()
    }

    /// Writes one value per document to `export`.
    pub fn writes_export<T>(self, export: &PerDocument<T>) -> Self {
        self.write(Data::Export(export.name.into()))
    }

    /// Writes these metadata keys of the document. (A project hook has no
    /// document, so it cannot write metadata.)
    pub fn writes_metadata(self, keys: &[&str]) -> Self {
        self.write_metadata(keys)
    }
}

impl Hook<Rewrite> {
    /// Writes these node kinds too.
    pub fn writes_nodes(mut self, kinds: impl IntoIterator<Item = Kind>) -> Self {
        for kind in kinds {
            self = self.write(Data::Node(kind.name().into()));
        }
        self
    }

    /// Writes these plugin-defined kinds (`custom:<kind>`) too.
    pub fn writes_custom(mut self, kinds: &[&str]) -> Self {
        for kind in kinds {
            self = self.write(custom(kind));
        }
        self
    }

    /// Writes anything but exports (name those with `writes_export`).
    pub fn writes_any(self) -> Self {
        self.write(Data::Any(Empty {}))
    }

    /// Writes one value per document to `export`.
    pub fn writes_export<T>(self, export: &PerDocument<T>) -> Self {
        self.write(Data::Export(export.name.into()))
    }

    /// Writes these metadata keys of the document. (A project hook has no
    /// document, so it cannot write metadata.)
    pub fn writes_metadata(self, keys: &[&str]) -> Self {
        self.write_metadata(keys)
    }
}

impl Hook<Project> {
    /// A hook run once per build, in `stage`, after everything it reads is
    /// complete for every document. `id` is unique within the plugin.
    pub fn project(id: &str, stage: Stage) -> Self {
        Hook::new(id, Scope::Project, stage, None)
    }

    /// Writes the whole value of `export`.
    pub fn writes_export<T>(self, export: &Whole<T>) -> Self {
        self.write(Data::Export(export.name.into()))
    }

    /// Generates documents.
    pub fn writes_documents(self) -> Self {
        self.write(Data::Documents(Empty {}))
    }

    /// Writes no build data (an `assemble` hook that only writes output
    /// files, say). Without it, or another `writes_*` call, a project hook
    /// writes anything.
    pub fn writes_nothing(mut self) -> Self {
        self.decl.writes.get_or_insert_with(Vec::new);
        self
    }
}

impl<S> Hook<S> {
    fn new(id: &str, scope: Scope, stage: Stage, writes: Option<Vec<Data>>) -> Self {
        Self {
            decl: HookDecl {
                id: id.into(),
                scope,
                stage,
                reads: None,
                writes,
                before: Vec::new(),
                after: Vec::new(),
            },
            _state: PhantomData,
        }
    }

    fn into_state<S2>(self) -> Hook<S2> {
        Hook {
            decl: self.decl,
            _state: PhantomData,
        }
    }

    fn read(mut self, data: Data) -> Self {
        self.decl.reads.get_or_insert_with(Vec::new).push(data);
        self
    }

    fn write(mut self, data: Data) -> Self {
        self.decl.writes.get_or_insert_with(Vec::new).push(data);
        self
    }

    /// Reads these node kinds. A document hook is only sent documents
    /// containing one of the node kinds it reads.
    pub fn reads_nodes(mut self, kinds: impl IntoIterator<Item = Kind>) -> Self {
        for kind in kinds {
            self = self.read(Data::Node(kind.name().into()));
        }
        self
    }

    /// Reads these plugin-defined kinds (`custom:<kind>`).
    pub fn reads_custom(mut self, kinds: &[&str]) -> Self {
        for kind in kinds {
            self = self.read(custom(kind));
        }
        self
    }

    /// Reads these metadata keys.
    pub fn reads_metadata(mut self, keys: &[&str]) -> Self {
        for key in keys {
            self = self.read(Data::Metadata((*key).into()));
        }
        self
    }

    /// Reads `export`, which the host delivers before the hook runs; see
    /// [`Context::read`].
    pub fn reads_export(self, export: &impl ExportHandle) -> Self {
        self.read(Data::Export(export.export_name().into()))
    }

    /// Reads anything. Unlike calling no `reads_*` method, this can be
    /// combined with node kinds, to relate the hook to every other one
    /// but only be sent documents with those kinds.
    pub fn reads_any(self) -> Self {
        self.read(Data::Any(Empty {}))
    }

    /// Reads the documents other hooks generate. Generated documents reach
    /// only hooks related to their generator, and this relates the hook to
    /// every hook that writes `documents` (see `writes_documents` on a
    /// project hook), so the documents those generate reach it. It is not a
    /// node filter: combine it with [`reads_nodes`](Self::reads_nodes) to
    /// still only be sent documents with those kinds.
    pub fn reads_documents(self) -> Self {
        self.read(Data::Documents(Empty {}))
    }

    fn write_metadata(mut self, keys: &[&str]) -> Self {
        for key in keys {
            self = self.write(Data::Metadata((*key).into()));
        }
        self
    }

    /// Runs before `hook`: `"<plugin>/<id>"` or `"<plugin>/*"`.
    pub fn before(mut self, hook: &str) -> Self {
        self.decl.before.push(hook.into());
        self
    }

    /// Runs after `hook`: `"<plugin>/<id>"` or `"<plugin>/*"`.
    pub fn after(mut self, hook: &str) -> Self {
        self.decl.after.push(hook.into());
        self
    }

    /// The declaration sent to the host.
    pub fn decl(&self) -> HookDecl {
        self.decl.clone()
    }
}

/// Checks the name a piece of data carries: an export name, a metadata
/// key or a custom node kind.
pub fn check_data(data: &Data) -> Result<(), String> {
    let well_formed =
        |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    match data {
        Data::Export(name) if !Data::is_valid_export_name(name) => Err(format!(
            "`{name}` is not a valid export name (use ASCII letters, digits, `-`, `_` and `.`)"
        )),
        Data::Metadata(key) if !well_formed(key) => Err(format!(
            "`{key}` is not a valid metadata key (it must be non-empty, without spaces)"
        )),
        Data::Node(kind) if !well_formed(kind.strip_prefix("custom:").unwrap_or(kind)) => {
            Err(format!("`{kind}` is not a valid node kind"))
        }
        _ => Ok(()),
    }
}

/// Checks the names in a declaration: export names, metadata keys and
/// custom kinds.
pub fn check_decl(decl: &HookDecl) -> Result<(), String> {
    for data in decl.reads.iter().chain(&decl.writes).flatten() {
        check_data(data).map_err(|e| format!("hook `{}`: {e}", decl.id))?;
    }
    Ok(())
}

/// Whether `writes` allows writing `data`.
fn allows(writes: &Option<Vec<Data>>, data: &Data) -> bool {
    match writes {
        None => true,
        Some(items) => items
            .iter()
            .any(|item| item == data || matches!(item, Data::Any(_))),
    }
}

/// Whether `writes` names the export `name`. Unlike other data, an export
/// is only written by a hook that names it: writing `any` (or declaring
/// no `writes`) does not cover exports.
fn allows_export(writes: &Option<Vec<Data>>, name: &str) -> bool {
    writes
        .iter()
        .flatten()
        .any(|item| matches!(item, Data::Export(x) if x == name))
}

fn undeclared(what: &str) -> PluginError {
    PluginError::new(format!(
        "{what} is not declared in the hook's writes (see `Hook::writes_*`)"
    ))
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

/// What a document hook's handler produces besides the document: metadata
/// changes (for an [`Inspect`] hook; a [`Rewrite`] hook changes the
/// document's metadata directly), export values, diagnostics and
/// dependencies.
pub struct DocumentOutput<S = Inspect> {
    writes: Option<Vec<Data>>,
    metadata: Metadata,
    exports: Metadata,
    diagnostics: Vec<Diagnostic>,
    dependencies: Vec<String>,
    error: Option<PluginError>,
    _state: PhantomData<fn() -> S>,
}

impl<S> fmt::Debug for DocumentOutput<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentOutput")
            .field("metadata", &self.metadata)
            .field("exports", &self.exports)
            .field("diagnostics", &self.diagnostics)
            .field("dependencies", &self.dependencies)
            .finish_non_exhaustive()
    }
}

impl<S> DocumentOutput<S> {
    fn new(writes: Option<Vec<Data>>) -> Self {
        Self {
            writes,
            metadata: Metadata::new(),
            exports: Metadata::new(),
            diagnostics: Vec::new(),
            dependencies: Vec::new(),
            error: None,
            _state: PhantomData,
        }
    }

    /// Sets this document's value of `export`. Fails if the hook does not
    /// declare that it writes it.
    pub fn export<T: Serialize>(&mut self, export: &PerDocument<T>, value: T) -> PluginResult<()> {
        if !allows_export(&self.writes, export.name) {
            return Err(undeclared(&format!("the export `{}`", export.name)));
        }
        self.exports
            .insert(export.name.into(), serde_json::to_value(value)?);
        Ok(())
    }

    /// [`DocumentOutput::export`] for an export known only by name, with
    /// an already encoded value (for value-based bindings).
    pub fn export_value(&mut self, name: &str, value: Value) -> PluginResult<()> {
        if !allows_export(&self.writes, name) {
            return Err(undeclared(&format!("the export `{name}`")));
        }
        self.exports.insert(name.into(), value);
        Ok(())
    }

    /// Reports a problem.
    pub fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Records a file the result depends on, as in
    /// [`lsdocs_protocol::ParseResult::dependencies`].
    pub fn depends_on(&mut self, path: impl Into<String>) {
        self.dependencies.push(path.into());
    }

    fn finish(self, document: Option<Document>) -> PluginResult<HookDocumentResult> {
        if let Some(error) = self.error {
            return Err(error);
        }
        Ok(HookDocumentResult {
            document,
            metadata: (!self.metadata.is_empty()).then_some(self.metadata),
            exports: self.exports,
            diagnostics: self.diagnostics,
            dependencies: self.dependencies,
        })
    }
}

impl DocumentOutput<Inspect> {
    /// Sets the metadata key `key`. Fails if the hook does not declare
    /// that it writes it.
    pub fn set_metadata(&mut self, key: &str, value: impl Serialize) -> PluginResult<()> {
        if !allows(&self.writes, &Data::Metadata(key.into())) {
            return Err(undeclared(&format!("the metadata key `{key}`")));
        }
        self.metadata
            .insert(key.into(), serde_json::to_value(value)?);
        Ok(())
    }

    /// Removes the metadata key `key`. If the hook does not declare that
    /// it writes it, the hook fails when the handler returns.
    pub fn remove_metadata(&mut self, key: &str) {
        if !allows(&self.writes, &Data::Metadata(key.into())) {
            self.error
                .get_or_insert_with(|| undeclared(&format!("the metadata key `{key}`")));
            return;
        }
        self.metadata.insert(key.into(), Value::Null);
    }
}

/// What a project hook's handler produces: export values, generated
/// documents, output files (in [`Stage::Assemble`]), diagnostics and
/// dependencies.
pub struct ProjectOutput {
    writes: Option<Vec<Data>>,
    result: HookProjectResult,
    error: Option<PluginError>,
}

impl fmt::Debug for ProjectOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectOutput")
            .field("result", &self.result)
            .finish_non_exhaustive()
    }
}

impl ProjectOutput {
    fn new(writes: Option<Vec<Data>>) -> Self {
        Self {
            writes,
            result: HookProjectResult::default(),
            error: None,
        }
    }

    /// Sets the whole value of `export`. Fails if the hook does not
    /// declare that it writes it.
    pub fn export<T: Serialize>(&mut self, export: &Whole<T>, value: T) -> PluginResult<()> {
        if !allows_export(&self.writes, export.name) {
            return Err(undeclared(&format!("the export `{}`", export.name)));
        }
        self.result
            .exports
            .insert(export.name.into(), serde_json::to_value(value)?);
        Ok(())
    }

    /// [`ProjectOutput::export`] for an export known only by name, with
    /// an already encoded value (for value-based bindings).
    pub fn export_value(&mut self, name: &str, value: Value) -> PluginResult<()> {
        if !allows_export(&self.writes, name) {
            return Err(undeclared(&format!("the export `{name}`")));
        }
        self.result.exports.insert(name.into(), value);
        Ok(())
    }

    /// Adds a generated document, with a `source` no other document has.
    /// If the hook does not declare that it writes documents, it fails
    /// when the handler returns.
    pub fn document(&mut self, document: Document) {
        if !allows(&self.writes, &Data::Documents(Empty {})) {
            self.error
                .get_or_insert_with(|| undeclared("generating documents"));
            return;
        }
        self.result.documents.push(document);
    }

    /// Adds an output file (in [`Stage::Assemble`]).
    pub fn file(&mut self, file: OutputFile) {
        self.result.files.push(file);
    }

    /// Reports a problem.
    pub fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.result.diagnostics.push(diagnostic);
    }

    /// Records a file the result depends on, as in
    /// [`lsdocs_protocol::ParseResult::dependencies`].
    pub fn depends_on(&mut self, path: impl Into<String>) {
        self.result.dependencies.push(path.into());
    }

    fn finish(self) -> PluginResult<HookProjectResult> {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.result),
        }
    }
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Runs a [`Hook<Inspect>`]: looks at a document and answers with
/// metadata changes and export values.
pub trait InspectDocument: Send + Sync + 'static {
    /// Runs the hook on one document.
    fn run(
        &self,
        doc: &Document,
        out: &mut DocumentOutput,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<()>> + Send;
}

/// Runs a [`Hook<Rewrite>`]: changes the document in place (its metadata
/// included).
pub trait RewriteDocument: Send + Sync + 'static {
    /// Runs the hook on one document.
    fn run(
        &self,
        doc: &mut Document,
        out: &mut DocumentOutput<Rewrite>,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<()>> + Send;
}

/// Runs a [`Hook<Project>`], once per build.
pub trait RunProject: Send + Sync + 'static {
    /// Runs the hook.
    fn run(
        &self,
        out: &mut ProjectOutput,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<()>> + Send;
}

/// A handler for a [`Hook<S>`]: [`InspectDocument`] for [`Inspect`],
/// [`RewriteDocument`] for [`Rewrite`], [`RunProject`] for [`Project`].
pub trait Handler<S>: Send + Sync + 'static {
    /// The handler, boxed for the plugin to hold.
    #[doc(hidden)]
    fn into_hook(self) -> BoxedHook;
}

/// A boxed handler (see [`Handler`]).
#[doc(hidden)]
pub struct BoxedHook(pub(crate) HookFn);

/// A boxed handler: of a document hook or of a project hook.
pub(crate) enum HookFn {
    Document(Box<dyn DynDocumentHook>),
    Project(Box<dyn DynProjectHook>),
}

/// Object-safe document hook.
pub(crate) trait DynDocumentHook: Send + Sync {
    fn run<'a>(
        &'a self,
        document: Document,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookDocumentResult>>;
}

/// Object-safe project hook.
pub(crate) trait DynProjectHook: Send + Sync {
    fn run<'a>(
        &'a self,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookProjectResult>>;
}

struct InspectFn<H>(H);
struct RewriteFn<H>(H);
struct ProjectFn<H>(H);

impl<H: InspectDocument> DynDocumentHook for InspectFn<H> {
    fn run<'a>(
        &'a self,
        document: Document,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookDocumentResult>> {
        Box::pin(async move {
            let mut out = DocumentOutput::<Inspect>::new(decl.writes.clone());
            self.0.run(&document, &mut out, ctx).await?;
            out.finish(None)
        })
    }
}

impl<H: RewriteDocument> DynDocumentHook for RewriteFn<H> {
    fn run<'a>(
        &'a self,
        mut document: Document,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookDocumentResult>> {
        Box::pin(async move {
            let mut out = DocumentOutput::<Rewrite>::new(decl.writes.clone());
            self.0.run(&mut document, &mut out, ctx).await?;
            out.finish(Some(document))
        })
    }
}

impl<H: RunProject> DynProjectHook for ProjectFn<H> {
    fn run<'a>(
        &'a self,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookProjectResult>> {
        Box::pin(async move {
            let mut out = ProjectOutput::new(decl.writes.clone());
            self.0.run(&mut out, ctx).await?;
            out.finish()
        })
    }
}

/// A handler of a hook declared at run time (see
/// [`crate::Plugin::dynamic_hook`]).
struct DynamicFn<H>(H);

impl<H: InspectDocument + RewriteDocument> DynDocumentHook for DynamicFn<H> {
    fn run<'a>(
        &'a self,
        mut document: Document,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookDocumentResult>> {
        Box::pin(async move {
            if rewrites(&decl.writes) {
                let mut out = DocumentOutput::<Rewrite>::new(decl.writes.clone());
                RewriteDocument::run(&self.0, &mut document, &mut out, ctx).await?;
                out.finish(Some(document))
            } else {
                let mut out = DocumentOutput::<Inspect>::new(decl.writes.clone());
                InspectDocument::run(&self.0, &document, &mut out, ctx).await?;
                out.finish(None)
            }
        })
    }
}

impl<H: RunProject> DynProjectHook for DynamicFn<H> {
    fn run<'a>(
        &'a self,
        decl: &'a HookDecl,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<HookProjectResult>> {
        Box::pin(async move {
            let mut out = ProjectOutput::new(decl.writes.clone());
            self.0.run(&mut out, ctx).await?;
            out.finish()
        })
    }
}

/// Whether a document hook with these `writes` may change the tree: it
/// writes a node kind or anything (omitted counts as anything).
fn rewrites(writes: &Option<Vec<Data>>) -> bool {
    writes.as_ref().is_none_or(|items| {
        items
            .iter()
            .any(|d| matches!(d, Data::Node(_) | Data::Any(_)))
    })
}

impl<H: InspectDocument> Handler<Inspect> for H {
    fn into_hook(self) -> BoxedHook {
        BoxedHook(HookFn::Document(Box::new(InspectFn(self))))
    }
}

impl<H: RewriteDocument> Handler<Rewrite> for H {
    fn into_hook(self) -> BoxedHook {
        BoxedHook(HookFn::Document(Box::new(RewriteFn(self))))
    }
}

impl<H: RunProject> Handler<Project> for H {
    fn into_hook(self) -> BoxedHook {
        BoxedHook(HookFn::Project(Box::new(ProjectFn(self))))
    }
}

/// Computes a hook's declaration for a session from its config name (a
/// builder's is fixed).
pub(crate) type DeclFn = Box<dyn Fn(&lsdocs_protocol::ConfigInfo) -> HookDecl + Send + Sync>;

/// A hook a plugin holds: its id, its declaration and its handler.
pub(crate) struct Registered {
    pub(crate) id: String,
    pub(crate) decl: DeclFn,
    pub(crate) run: HookFn,
}

impl Registered {
    /// A hook from the builder.
    pub(crate) fn new<S>(hook: Hook<S>, run: HookFn) -> Self {
        let decl = hook.decl;
        Self {
            id: decl.id.clone(),
            decl: Box::new(move |_| decl.clone()),
            run,
        }
    }
}

impl Registered {
    /// A hook declared at run time: the same handler serves whichever
    /// scope and writes `decl` has.
    pub(crate) fn dynamic<H>(decl: HookDecl, handler: H) -> Self
    where
        H: InspectDocument + RewriteDocument + RunProject,
    {
        let run = match decl.scope {
            Scope::Document => HookFn::Document(Box::new(DynamicFn(handler))),
            Scope::Project => HookFn::Project(Box::new(DynamicFn(handler))),
        };
        Self {
            id: decl.id.clone(),
            decl: Box::new(move |_| decl.clone()),
            run,
        }
    }
}

/// The export names a declaration reads.
pub(crate) fn exports_read(decl: &HookDecl) -> Vec<String> {
    decl.reads
        .iter()
        .flatten()
        .filter_map(|d| match d {
            Data::Export(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{Hook, Kind, Stage, check_decl};
    use lsdocs_doctree::Node;

    #[test]
    fn reads_documents_wire_json() {
        for hook in [
            Hook::project("p", Stage::Assemble).reads_documents().decl(),
            Hook::document("d", Stage::Structure)
                .reads_documents()
                .decl(),
            Hook::document("r", Stage::Structure)
                .writes_any()
                .reads_documents()
                .decl(),
        ] {
            check_decl(&hook).unwrap();
            let json = serde_json::to_value(&hook).unwrap();
            assert_eq!(json["reads"], serde_json::json!([{"documents": {}}]));
        }
    }

    #[test]
    fn writes_nothing_wire_json() {
        let hook = Hook::project("p", Stage::Assemble).writes_nothing().decl();
        check_decl(&hook).unwrap();
        let json = serde_json::to_value(&hook).unwrap();
        assert_eq!(json["writes"], serde_json::json!([]));
        let hook = Hook::project("p", Stage::Assemble)
            .writes_nothing()
            .writes_documents()
            .decl();
        let json = serde_json::to_value(&hook).unwrap();
        assert_eq!(json["writes"], serde_json::json!([{"documents": {}}]));
        let json = serde_json::to_value(Hook::project("p", Stage::Assemble).decl()).unwrap();
        assert!(json.get("writes").is_none());
    }

    /// The `type` const of each variant of `Node`'s schema, minus `custom`
    /// (plugin-defined kinds are not core kinds).
    fn node_type_names() -> Vec<String> {
        let schema = serde_json::to_value(schemars::schema_for!(Node)).unwrap();
        let mut names: Vec<String> = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v["properties"]["type"]["const"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .filter(|n| n != "custom")
            .collect();
        names.sort();
        names
    }

    #[test]
    fn kinds_match_the_doctree_schema() {
        let from_schema = node_type_names();
        assert!(from_schema.len() > 20);
        let mut ours: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
        ours.sort();
        assert_eq!(ours, from_schema);
    }
}

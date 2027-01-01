//! Hooks: what a plugin does to the documents between parsing and
//! rendering, declared by what it reads and writes.
//!
//! A hook is declared with a [`Hook`] builder and run by a handler struct.
//! The builder's state says what the handler may change, and so which
//! handler trait it implements:
//!
//! | Builder | Handler | Answers with |
//! |---|---|---|
//! | [`Hook::document`] writing no node kind: [`Hook<Inspect>`] | [`InspectDocument`] | a metadata patch and collection entries |
//! | [`Hook::document`] after `writes_nodes` / `writes_custom` / `writes_directive` / `writes_role` / `writes_all_nodes`: [`Hook<Rewrite>`] | [`RewriteDocument`] | the changed document |
//! | [`Hook::project`]: [`Hook<Project>`] | [`RunProject`] | collection entries, documents |
//!
//! Plugins share data through **collections**: named lists of entries that
//! any hook may add to and any hook may read. A [`Collection<T>`] is a
//! typed handle, local to a plugin; `T` derives
//! [`Shape`](crate::Shape), and the hook's declaration carries that shape.
//! Another plugin reading the same collection declares its own handle,
//! with its own type, under the same name: the host checks the writer's
//! shape provides the reader's, and gives each reader its own fields.
//!
//! ```
//! use lsdocs_plugin_sdk::hooks::{
//!     Collection, DocumentOutput, Hook, InspectDocument, ProjectOutput, RunProject,
//! };
//! use lsdocs_plugin_sdk::doctree::Document;
//! use lsdocs_plugin_sdk::protocol::Stage;
//! use lsdocs_plugin_sdk::{Context, Kind, Plugin, PluginResult, Shape};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Shape)]
//! struct NavEntry {
//!     title: String,
//! }
//!
//! const NAV_ENTRIES: Collection<NavEntry> = Collection::new("nav-entries");
//! const NAV_TREE: Collection<Vec<String>> = Collection::new("nav-tree");
//!
//! struct Entries;
//!
//! impl InspectDocument for Entries {
//!     async fn run(&self, doc: &Document, out: &mut DocumentOutput, _ctx: &Context) -> PluginResult<()> {
//!         out.add(&NAV_ENTRIES, NavEntry { title: doc.title().unwrap_or_default() })
//!     }
//! }
//!
//! struct Tree;
//!
//! impl RunProject for Tree {
//!     async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
//!         let entries = ctx.entries(&NAV_ENTRIES)?;
//!         out.add(&NAV_TREE, entries.iter().map(|e| e.value.title.clone()).collect())
//!     }
//! }
//!
//! struct Apply;
//!
//! impl InspectDocument for Apply {
//!     async fn run(&self, _doc: &Document, out: &mut DocumentOutput, ctx: &Context) -> PluginResult<()> {
//!         let tree = ctx.entries(&NAV_TREE)?;
//!         out.set_metadata("nav", tree.first().map(|e| &e.value))
//!     }
//! }
//!
//! let plugin = Plugin::new("transform-nav", "1.0.0")
//!     .hook(
//!         Hook::document("entries", Stage::Layout)
//!             .reads_nodes([Kind::Section])
//!             .reads_metadata(&["title"])
//!             .writes(&NAV_ENTRIES),
//!         Entries,
//!     )
//!     .hook(
//!         Hook::project("tree", Stage::Layout)
//!             .reads(&NAV_ENTRIES)
//!             .writes(&NAV_TREE),
//!         Tree,
//!     )
//!     .hook(
//!         Hook::document("apply", Stage::Layout)
//!             .reads(&NAV_TREE)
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
//! let _ = Plugin::new("shout", "1.0.0").hook(Hook::document("shout", Stage::Layout), Shout);
//! ```
//!
//! and an entry must have the collection's type:
//!
//! ```compile_fail
//! use lsdocs_plugin_sdk::hooks::{Collection, DocumentOutput, InspectDocument};
//! use lsdocs_plugin_sdk::doctree::Document;
//! use lsdocs_plugin_sdk::{Context, PluginResult};
//!
//! const COUNTS: Collection<u32> = Collection::new("counts");
//!
//! struct Count;
//!
//! impl InspectDocument for Count {
//!     async fn run(&self, _doc: &Document, out: &mut DocumentOutput, _ctx: &Context) -> PluginResult<()> {
//!         out.add(&COUNTS, "many")
//!     }
//! }
//! ```

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_protocol::doctree::{Document, Metadata, Value};
use lsdocs_protocol::{
    CollectionItem, Data, Diagnostic, Empty, Entries, Entry, FileEntry, HookDecl,
    HookDocumentResult, HookProjectResult, RenderResult, RenderedPage, Scope, Stage,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::shape::Shaped;
use crate::{BoxFuture, Context, PluginError, PluginResult};

/// A core node kind of the document tree.
///
/// Declarations name kinds with this instead of strings, so a typo is a
/// compile error. [`Kind::name`] is the `type` string of the kind's nodes
/// (and [`lsdocs_protocol::doctree::Node::kind`]). Plugin-defined
/// (`custom:<kind>`) nodes, directives and roles are named by name
/// instead (`reads_custom`, `reads_directive`, `reads_role`).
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
    /// The `subscript` node.
    Subscript,
    /// The `superscript` node.
    Superscript,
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
        Kind::Subscript,
        Kind::Superscript,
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
            Kind::Subscript => "subscript",
            Kind::Superscript => "superscript",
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
// Collections
// ---------------------------------------------------------------------------

/// A typed handle for the collection `name`, whose entries are `T`s.
///
/// `T` implements [`Shaped`] (derive it with [`Shape`](crate::Shape)): a
/// hook that [`reads`](Hook::reads) or [`writes`](Hook::writes) the
/// collection declares `T`'s shape with it. The name is checked when the
/// session starts ([`crate::Plugin::setup`]).
pub struct Collection<T> {
    name: &'static str,
    _type: PhantomData<fn() -> T>,
}

impl<T> Collection<T> {
    /// A handle for the collection `name`: non-empty, ASCII letters,
    /// digits, `-`, `_` and `.`.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _type: PhantomData,
        }
    }

    /// The collection's name.
    pub const fn name(&self) -> &'static str {
        self.name
    }
}

impl<T: Shaped> Collection<T> {
    /// The data item naming this collection with `T`'s shape, for
    /// [`crate::Renderer::reads`] and [`crate::Renderer::writes`] (hooks
    /// use [`Hook::reads`] and [`Hook::writes`]).
    pub fn data(&self) -> Data {
        Data::Collection(CollectionItem {
            name: self.name.into(),
            shape: T::shape(),
        })
    }
}

impl<T> Clone for Collection<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Collection<T> {}

impl<T> fmt::Debug for Collection<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Collection").field(&self.name).finish()
    }
}

/// The host's `pages` collection: one entry per rendered page, read by
/// [`Stage::Index`] and [`Stage::Audit`] hooks.
pub const PAGES: Collection<RenderedPage> = Collection::new(lsdocs_protocol::PAGES);

/// The host's `files` collection: files the host writes to the output at
/// the end of the build. Any hook or renderer may write it, and a
/// [`Stage::Index`] hook may read what was written before render; write a file
/// to the stash with [`crate::Stash::write`] first, or give its bytes.
pub const FILES: Collection<FileEntry> = Collection::new(lsdocs_protocol::FILES);

/// An entry of a collection as a reader gets it: the value, the plugin
/// that wrote it and, for a document hook or a renderer, the document it
/// was called on.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryOf<T> {
    /// The writing plugin's name.
    pub from: String,
    /// The document the writer was called on, if it was a document hook
    /// or a renderer.
    pub source: Option<String>,
    /// The entry.
    pub value: T,
}

/// Collections delivered to one plugin (by `collection` requests, or by
/// its own hooks in [`crate::testing::run`]), shared by its contexts.
#[derive(Default)]
pub(crate) struct Collections {
    entries: Mutex<HashMap<Key, Arc<Vec<Entry>>>>,
    decoded: Mutex<HashMap<(Key, TypeId), Arc<dyn Any + Send + Sync>>>,
}

/// A collection of one format: the format's name and the collection's.
type Key = (String, String);

impl Collections {
    /// Keeps `entries` as the collection `name` of `format`, replacing what
    /// was there.
    pub(crate) fn deliver(&self, format: &str, name: String, entries: Vec<Entry>) {
        let key = (format.to_owned(), name);
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        decoded.retain(|(k, _), _| *k != key);
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, Arc::new(entries));
    }

    /// The collection `name` of `format` as delivered.
    pub(crate) fn raw(&self, format: &str, name: &str) -> Option<Arc<Vec<Entry>>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(format.to_owned(), name.to_owned()))
            .cloned()
    }

    /// The collection of `format` that `c` names, decoded once per type.
    pub(crate) fn read<T: DeserializeOwned + Send + Sync + 'static>(
        &self,
        format: &str,
        c: &Collection<T>,
    ) -> PluginResult<Arc<Vec<EntryOf<T>>>> {
        let name = c.name;
        let key = ((format.to_owned(), name.to_owned()), TypeId::of::<T>());
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = decoded.get(&key) {
            return Arc::clone(value)
                .downcast::<Vec<EntryOf<T>>>()
                .map_err(|_| {
                    PluginError::new(format!("the collection `{name}` has another type"))
                });
        }
        let raw = self.raw(format, name).ok_or_else(|| {
            PluginError::new(format!("the collection `{name}` has not been delivered"))
        })?;
        let entries = raw
            .iter()
            .map(|e| {
                Ok(EntryOf {
                    from: e.from.clone(),
                    source: e.source.clone(),
                    value: T::deserialize(&e.value).map_err(|err| {
                        PluginError::new(format!(
                            "cannot decode an entry of the collection `{name}` from {}: {err}",
                            e.from
                        ))
                    })?,
                })
            })
            .collect::<PluginResult<Vec<_>>>()?;
        let value = Arc::new(entries);
        decoded.insert(key, value.clone());
        Ok(value)
    }
}

/// Adds an entry to a [`RenderResult`], for a renderer that writes a
/// collection ([`crate::Renderer::writes`]).
pub trait RenderResultExt {
    /// Adds `value` to the collection `c`.
    fn add<T: Serialize>(&mut self, c: &Collection<T>, value: T) -> PluginResult<()>;
}

impl RenderResultExt for RenderResult {
    fn add<T: Serialize>(&mut self, c: &Collection<T>, value: T) -> PluginResult<()> {
        self.entries
            .entry(c.name.into())
            .or_default()
            .push(serde_json::to_value(value)?);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// The builder
// ---------------------------------------------------------------------------

/// [`Hook`] state: a document hook that writes no node kind. Its handler
/// is an [`InspectDocument`], which answers with metadata and entries.
#[derive(Debug)]
pub enum Inspect {}

/// [`Hook`] state: a document hook that writes node kinds, directives or
/// roles. Its handler is a [`RewriteDocument`], which answers with the
/// document.
#[derive(Debug)]
pub enum Rewrite {}

/// [`Hook`] state: a project hook. Its handler is a [`RunProject`].
#[derive(Debug)]
pub enum Project {}

/// Named hook priorities, like logging levels: a hook's order within its
/// stage, lower first. Any number from 0 to 999 is allowed.
#[derive(Debug, Clone, Copy)]
pub struct Priority;

impl Priority {
    /// Before nearly everything else in the stage.
    pub const FIRST: u16 = 100;
    /// Rewriting content others read.
    pub const EARLY: u16 = 300;
    /// The default.
    pub const NORMAL: u16 = lsdocs_protocol::DEFAULT_PRIORITY;
    /// Reading what the earlier hooks produced.
    pub const LATE: u16 = 700;
    /// After nearly everything else in the stage.
    pub const LAST: u16 = 900;
}

/// A hook declaration. The state `S` ([`Inspect`], [`Rewrite`] or
/// [`Project`]) says what the hook may change, and so which handler it
/// takes in [`crate::Plugin::hook`].
///
/// A hook reads and writes only what its `reads_*` and `writes_*` calls
/// name: a hook that calls none reads or writes nothing.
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
    /// Writes (changes or produces) these node kinds: the handler
    /// rewrites the document.
    pub fn writes_nodes(self, kinds: impl IntoIterator<Item = Kind>) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_nodes(kinds)
    }

    /// Writes these plugin-defined kinds (`custom:<kind>`): the handler
    /// rewrites the document.
    pub fn writes_custom(self, kinds: &[&str]) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_custom(kinds)
    }

    /// Writes `directive` nodes named `name` (replacing them, say): the
    /// handler rewrites the document.
    pub fn writes_directive(self, name: &str) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_directive(name)
    }

    /// Writes `role` nodes named `name`, or every role of a domain
    /// (`"py:*"`): the handler rewrites the document.
    pub fn writes_role(self, name: &str) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_role(name)
    }

    /// Writes nodes of any known kind: the handler rewrites the document.
    /// See [`Hook::<Rewrite>::writes_all_nodes`].
    pub fn writes_all_nodes(self) -> Hook<Rewrite> {
        self.into_state::<Rewrite>().writes_all_nodes()
    }
}

impl Hook<Rewrite> {
    /// Writes (changes or produces) these node kinds too.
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

    /// Writes `directive` nodes named `name` too.
    pub fn writes_directive(self, name: &str) -> Self {
        self.write(Data::Directive(name.into()))
    }

    /// Writes `role` nodes named `name` (or a `"<domain>:*"` pattern) too.
    pub fn writes_role(self, name: &str) -> Self {
        self.write(Data::Role(name.into()))
    }

    /// Writes nodes of any known kind (`{"node": "*"}`): for a hook that
    /// expands its own placeholders into content of any kind. Metadata
    /// keys and collections it writes are still named on their own.
    pub fn writes_all_nodes(self) -> Self {
        self.write(Data::Node("*".into()))
    }
}

impl Hook<Inspect> {
    /// A hook run once per document, in `stage`. `id` is unique within the
    /// plugin.
    pub fn document(id: &str, stage: Stage) -> Self {
        Hook::new(id, Scope::Document, stage)
    }

    /// Writes these metadata keys of the document. (A project hook has no
    /// document, so it cannot write metadata.)
    pub fn writes_metadata(self, keys: &[&str]) -> Self {
        self.write_metadata(keys)
    }
}

impl Hook<Rewrite> {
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
        Hook::new(id, Scope::Project, stage)
    }

    /// Generates documents.
    pub fn writes_documents(self) -> Self {
        self.write(Data::Documents(Empty {}))
    }
}

impl<S> Hook<S> {
    fn new(id: &str, scope: Scope, stage: Stage) -> Self {
        Self {
            decl: HookDecl {
                id: id.into(),
                scope,
                stage,
                priority: Priority::NORMAL,
                reads: Vec::new(),
                writes: Vec::new(),
                formats: Vec::new(),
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
        self.decl.reads.push(data);
        self
    }

    fn write(mut self, data: Data) -> Self {
        self.decl.writes.push(data);
        self
    }

    /// Reads these node kinds. A document hook is only sent documents
    /// containing a node kind, directive or role it reads.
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

    /// Reads `directive` nodes named `name`, e.g. `"note"`.
    pub fn reads_directive(self, name: &str) -> Self {
        self.read(Data::Directive(name.into()))
    }

    /// Reads `role` nodes named `name`, e.g. `"py:func"`, or every role of
    /// a domain (`"py:*"`).
    pub fn reads_role(self, name: &str) -> Self {
        self.read(Data::Role(name.into()))
    }

    /// Reads these metadata keys.
    pub fn reads_metadata(mut self, keys: &[&str]) -> Self {
        for key in keys {
            self = self.read(Data::Metadata((*key).into()));
        }
        self
    }

    /// Reads the collection `c`, with `T`'s shape. The host delivers it,
    /// complete, before the hook runs; see [`Context::entries`].
    pub fn reads<T: Shaped>(self, c: &Collection<T>) -> Self {
        self.read(c.data())
    }

    /// Writes entries to the collection `c`, with `T`'s shape; see
    /// [`DocumentOutput::add`] and [`ProjectOutput::add`].
    pub fn writes<T: Shaped>(self, c: &Collection<T>) -> Self {
        self.write(c.data())
    }

    fn write_metadata(mut self, keys: &[&str]) -> Self {
        for key in keys {
            self = self.write(Data::Metadata((*key).into()));
        }
        self
    }

    /// Its order within its stage: lower runs first (see [`Priority`]).
    /// A hook that sets none has [`Priority::NORMAL`].
    pub fn priority(mut self, priority: u16) -> Self {
        self.decl.priority = priority;
        self
    }

    /// Runs only for these formats, e.g. `&["html"]`: for a hook whose
    /// work no other format has a use for.
    pub fn formats(mut self, names: &[&str]) -> Self {
        self.decl
            .formats
            .extend(names.iter().map(|&n| n.to_owned()));
        self
    }

    /// Reads the format, so [`Context::format`] has it. The hook then runs
    /// for each format on its own, where the result of one that does not
    /// may serve them all.
    pub fn reads_format(self) -> Self {
        self.read(Data::Format(Empty {}))
    }

    /// The declaration sent to the host.
    pub fn decl(&self) -> HookDecl {
        self.decl.clone()
    }
}

/// Checks the name a piece of data carries: a collection name, a
/// metadata key, a node kind, a directive or a role. `*` is only a node
/// kind (`{"node": "*"}`) or the end of a role pattern (`"py:*"`).
pub fn check_data(data: &Data) -> Result<(), String> {
    let well_formed =
        |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    let starry = |s: &str| s.contains('*');
    match data {
        Data::Collection(item) if !Data::is_valid_collection_name(&item.name) => Err(format!(
            "`{}` is not a valid collection name (use ASCII letters, digits, `-`, `_` and `.`)",
            item.name
        )),
        Data::Metadata(key) if !well_formed(key) || starry(key) => Err(format!(
            "`{key}` is not a valid metadata key (it must be non-empty, without spaces or `*`)"
        )),
        Data::Node(kind) if kind == "*" => Ok(()),
        Data::Node(kind)
            if !well_formed(kind.strip_prefix("custom:").unwrap_or(kind)) || starry(kind) =>
        {
            Err(format!("`{kind}` is not a valid node kind"))
        }
        Data::Directive(name) if !well_formed(name) || starry(name) => {
            Err(format!("`{name}` is not a valid directive name"))
        }
        Data::Role(name)
            if !well_formed(name)
                || starry(
                    name.strip_suffix(":*")
                        .filter(|d| !d.is_empty())
                        .unwrap_or(name),
                ) =>
        {
            Err(format!(
                "`{name}` is not a valid role name (a pattern is `<domain>:*`)"
            ))
        }
        _ => Ok(()),
    }
}

/// Checks a declaration: its priority (0 to 999), that it does not read
/// `documents`, and its names: collection names, metadata keys,
/// node kinds, directives and roles.
pub fn check_decl(decl: &HookDecl) -> Result<(), String> {
    if decl.priority > lsdocs_protocol::MAX_PRIORITY {
        return Err(format!(
            "hook `{}`: priority {} is above {}",
            decl.id,
            decl.priority,
            lsdocs_protocol::MAX_PRIORITY
        ));
    }
    if decl.reads.iter().any(|d| matches!(d, Data::Documents(_))) {
        return Err(format!(
            "hook `{}`: documents is write-only; every hook from `draft` on sees every page",
            decl.id
        ));
    }
    for data in decl.reads.iter().chain(&decl.writes) {
        check_data(data).map_err(|e| format!("hook `{}`: {e}", decl.id))?;
    }
    Ok(())
}

/// Checks a renderer's `reads` and `writes`: collections only.
pub fn check_render(reads: &[Data], writes: &[Data]) -> Result<(), String> {
    for data in reads.iter().chain(writes) {
        if !matches!(data, Data::Collection(_)) {
            return Err(format!(
                "a renderer reads and writes collections only, not {}",
                serde_json::to_string(data).unwrap_or_default()
            ));
        }
        check_data(data).map_err(|e| format!("renderer: {e}"))?;
    }
    Ok(())
}

/// Whether `writes` names the metadata key or the document set `data`.
fn allows(writes: &[Data], data: &Data) -> bool {
    writes.iter().any(|item| item == data)
}

/// Whether `writes` names the collection `name`.
fn allows_collection(writes: &[Data], name: &str) -> bool {
    writes
        .iter()
        .any(|item| matches!(item, Data::Collection(c) if c.name == name))
}

fn undeclared(what: &str) -> PluginError {
    PluginError::new(format!(
        "{what} is not declared in the hook's writes (see `Hook::writes_*`)"
    ))
}

fn add_entry(entries: &mut Entries, writes: &[Data], name: &str, value: Value) -> PluginResult<()> {
    if !allows_collection(writes, name) {
        return Err(undeclared(&format!("the collection `{name}`")));
    }
    entries.entry(name.into()).or_default().push(value);
    Ok(())
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

/// What a document hook's handler produces besides the document: metadata
/// changes (for an [`Inspect`] hook; a [`Rewrite`] hook changes the
/// document's metadata directly), collection entries, diagnostics and
/// dependencies.
pub struct DocumentOutput<S = Inspect> {
    writes: Vec<Data>,
    metadata: Metadata,
    entries: Entries,
    diagnostics: Vec<Diagnostic>,
    dependencies: Vec<String>,
    error: Option<PluginError>,
    _state: PhantomData<fn() -> S>,
}

impl<S> fmt::Debug for DocumentOutput<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentOutput")
            .field("metadata", &self.metadata)
            .field("entries", &self.entries)
            .field("diagnostics", &self.diagnostics)
            .field("dependencies", &self.dependencies)
            .finish_non_exhaustive()
    }
}

impl<S> DocumentOutput<S> {
    fn new(writes: Vec<Data>) -> Self {
        Self {
            writes,
            metadata: Metadata::new(),
            entries: Entries::new(),
            diagnostics: Vec::new(),
            dependencies: Vec::new(),
            error: None,
            _state: PhantomData,
        }
    }

    /// Adds `value` to the collection `c` (the host notes this document as
    /// the entry's `source`). Fails if the hook does not declare that it
    /// writes `c`.
    pub fn add<T: Serialize>(&mut self, c: &Collection<T>, value: T) -> PluginResult<()> {
        add_entry(
            &mut self.entries,
            &self.writes,
            c.name,
            serde_json::to_value(value)?,
        )
    }

    /// [`DocumentOutput::add`] for a collection known only by name, with
    /// an already encoded value (for value-based bindings).
    pub fn add_value(&mut self, name: &str, value: Value) -> PluginResult<()> {
        add_entry(&mut self.entries, &self.writes, name, value)
    }

    /// Reports a problem.
    pub fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Records a file the result depends on, or a directory for the list of
    /// what is directly in it, as in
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
            entries: self.entries,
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

/// What a project hook's handler produces: collection entries, generated
/// documents, diagnostics and dependencies.
pub struct ProjectOutput {
    writes: Vec<Data>,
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
    fn new(writes: Vec<Data>) -> Self {
        Self {
            writes,
            result: HookProjectResult::default(),
            error: None,
        }
    }

    /// Adds `value` to the collection `c`. Fails if the hook does not
    /// declare that it writes `c`.
    pub fn add<T: Serialize>(&mut self, c: &Collection<T>, value: T) -> PluginResult<()> {
        add_entry(
            &mut self.result.entries,
            &self.writes,
            c.name,
            serde_json::to_value(value)?,
        )
    }

    /// [`ProjectOutput::add`] for a collection known only by name, with
    /// an already encoded value (for value-based bindings).
    pub fn add_value(&mut self, name: &str, value: Value) -> PluginResult<()> {
        add_entry(&mut self.result.entries, &self.writes, name, value)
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

    /// Reports a problem.
    pub fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.result.diagnostics.push(diagnostic);
    }

    /// Records a file the result depends on, or a directory for the list of
    /// what is directly in it, as in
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
/// metadata changes and collection entries.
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
/// writes a node kind, a directive or a role.
fn rewrites(writes: &[Data]) -> bool {
    writes
        .iter()
        .any(|d| matches!(d, Data::Node(_) | Data::Directive(_) | Data::Role(_)))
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

/// Computes a hook's declaration for a session from its setup (that of
/// [`crate::Plugin::hook`] is fixed); none if the session has no such hook.
pub(crate) type DeclFn = Box<dyn Fn(&crate::Setup) -> Option<HookDecl> + Send + Sync>;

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
            decl: Box::new(move |_| Some(decl.clone())),
            run,
        }
    }

    /// A hook whose declaration depends on the session's setup.
    pub(crate) fn from_setup<S>(
        id: &str,
        declare: impl Fn(&crate::Setup) -> Option<Hook<S>> + Send + Sync + 'static,
        run: HookFn,
    ) -> Self {
        Self {
            id: id.to_owned(),
            decl: Box::new(move |setup| declare(setup).map(|hook| hook.decl)),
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
            decl: Box::new(move |_| Some(decl.clone())),
            run,
        }
    }
}

/// The names of the collections among `data` (a declaration's reads or
/// writes).
pub fn collections_read(reads: &[Data]) -> Vec<String> {
    reads
        .iter()
        .filter_map(|d| match d {
            Data::Collection(c) => Some(c.name.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::Shape;
    use lsdocs_doctree::Node;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Serialize, Deserialize, Shape)]
    struct Asset {
        path: crate::shape::OutputPath,
        kind: String,
    }

    const ASSETS: Collection<Asset> = Collection::new("html-assets");

    #[test]
    fn collection_items_carry_their_shape() {
        let decl = Hook::project("css", Stage::Layout).writes(&ASSETS).decl();
        assert_eq!(
            serde_json::to_value(&decl.writes).unwrap(),
            json!([{"collection": {"name": "html-assets", "shape": Asset::shape()}}])
        );
        assert_eq!(decl.reads, vec![]);
        check_decl(&decl).unwrap();
    }

    #[test]
    fn priority_is_declared() {
        let hook = Hook::document("x", Stage::Edit).priority(Priority::LATE);
        assert_eq!(hook.decl().priority, 700);
        assert_eq!(Hook::document("y", Stage::Generate).decl().priority, 500);
        assert_eq!(
            [
                Priority::FIRST,
                Priority::EARLY,
                Priority::NORMAL,
                Priority::LATE,
                Priority::LAST
            ],
            [100, 300, 500, 700, 900]
        );
    }

    #[test]
    fn declarations_always_carry_reads_and_writes() {
        let json = serde_json::to_value(Hook::project("p", Stage::Index).decl()).unwrap();
        assert_eq!(json["reads"], json!([]));
        assert_eq!(json["writes"], json!([]));
    }

    #[test]
    fn adding_to_an_undeclared_collection_fails() {
        let mut out = ProjectOutput::new(vec![]);
        let err = out
            .add(
                &ASSETS,
                Asset {
                    path: "a.css".into(),
                    kind: "css".into(),
                },
            )
            .unwrap_err();
        assert!(err.message().contains("html-assets"), "{err}");
        let mut out = DocumentOutput::<Inspect>::new(vec![ASSETS.data()]);
        out.add_value("html-assets", json!({"path": "a.css", "kind": "css"}))
            .unwrap();
        assert!(out.add_value("other", json!(1)).is_err());
    }

    #[test]
    fn role_patterns_in_declarations() {
        let decl = Hook::document("r", Stage::Edit)
            .reads_role("py:*")
            .reads_directive("note")
            .writes_role("py:*")
            .writes_all_nodes()
            .decl();
        assert_eq!(
            decl.reads,
            vec![Data::Role("py:*".into()), Data::Directive("note".into())]
        );
        assert_eq!(
            decl.writes,
            vec![Data::Role("py:*".into()), Data::Node("*".into())]
        );
        check_decl(&decl).unwrap();
        assert!(rewrites(&decl.writes));
        for bad in [
            Data::Role("*".into()),
            Data::Role(":*".into()),
            Data::Directive("*".into()),
            Data::Metadata("*".into()),
            Data::Node("custom:*".into()),
        ] {
            assert!(check_data(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn renderers_declare_collections_only() {
        assert!(check_render(&[ASSETS.data()], &[]).is_ok());
        assert!(check_render(&[Data::Node("heading".into())], &[]).is_err());
    }

    #[test]
    fn documents_are_write_only() {
        let mut decl = Hook::document("d", Stage::Draft).decl();
        decl.reads.push(Data::Documents(Empty {}));
        let err = check_decl(&decl).unwrap_err();
        assert!(err.contains("documents is write-only"), "{err}");
        check_decl(
            &Hook::project("g", Stage::Generate)
                .writes_documents()
                .decl(),
        )
        .unwrap();
    }

    #[test]
    fn priority_above_999_is_rejected() {
        check_decl(&Hook::document("d", Stage::Edit).priority(999).decl()).unwrap();
        let err = check_decl(&Hook::document("d", Stage::Edit).priority(1000).decl()).unwrap_err();
        assert!(err.contains("priority 1000"), "{err}");
    }

    /// The `type` const of each variant of `Node`'s schema, minus `custom`,
    /// `directive` and `role` (named by name, not by `Kind`).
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
            .filter(|n| !matches!(n.as_str(), "custom" | "directive" | "role"))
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

//! Drawing nodes: how a plugin says what its own node kinds look like in
//! a format.
//!
//! [`Plugin::draw`](crate::Plugin::draw) registers a [`Draw`] handler for
//! one of the kinds the plugin defines. Renderers have those nodes drawn
//! without doing anything for it: the document a
//! [`Renderer`](crate::Renderer) gets has what the plugins drew in their
//! place.
//!
//! ```
//! use lsdocs_plugin_sdk::doctree::{Custom, Node};
//! use lsdocs_plugin_sdk::draw::{Draw, Drawing};
//! use lsdocs_plugin_sdk::protocol::{Defines, NodeDefinition};
//! use lsdocs_plugin_sdk::{Context, Plugin, PluginResult};
//!
//! /// `custom:keys`: its children, as keys of a keyboard.
//! struct Keys;
//!
//! impl Draw for Keys {
//!     async fn draw(
//!         &self,
//!         node: &Custom,
//!         out: &mut Drawing,
//!         _ctx: &Context,
//!     ) -> PluginResult<Option<Vec<Node>>> {
//!         let mut nodes = vec![out.raw("<kbd>")];
//!         nodes.extend(node.children.iter().cloned());
//!         nodes.push(out.raw("</kbd>"));
//!         Ok(Some(nodes))
//!     }
//! }
//!
//! let plugin = Plugin::new("keys", "1.0.0")
//!     .defines(|_| Defines {
//!         nodes: vec![NodeDefinition {
//!             name: "custom:keys".into(),
//!             ..NodeDefinition::default()
//!         }],
//!         ..Defines::default()
//!     })
//!     .draw("keys", &["html"], Keys);
//! ```

use std::collections::BTreeMap;
use std::future::Future;

use lsdocs_protocol::doctree::{Custom, Node, Raw};
use lsdocs_protocol::{
    Diagnostic, DrawParams, DrawResult, FileEntry, FormatInfo, HostRenderParams,
};

use crate::{BoxFuture, Context, PluginError, PluginResult};

/// Draws the nodes of one kind. See the [module docs](self).
pub trait Draw: Send + Sync + 'static {
    /// What stands for `node`: [`Drawing::raw`] nodes for what the plugin
    /// draws, and around or between them nodes the renderer draws, usually
    /// the node's children. `None` if the plugin does not draw this one.
    /// The format is [`Drawing::format`]. It may not use
    /// [`Context::host_parse`], which could wait for a parser that waits
    /// for this drawing.
    fn draw(
        &self,
        node: &Custom,
        out: &mut Drawing,
        ctx: &Context,
    ) -> impl Future<Output = PluginResult<Option<Vec<Node>>>> + Send;
}

/// What a [`Draw`] handler adds besides the nodes it returns.
#[derive(Debug)]
pub struct Drawing {
    format: FormatInfo,
    source: String,
    files: Vec<FileEntry>,
    diagnostics: Vec<Diagnostic>,
    dependencies: Vec<String>,
}

impl Drawing {
    /// The format to draw for.
    pub fn format(&self) -> &FormatInfo {
        &self.format
    }

    /// The path of the document the node is in.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// `text` in the format's markup, which the renderer writes as it is.
    pub fn raw(&self, text: impl Into<String>) -> Node {
        Node::Raw(Raw {
            format: self.format.markup.clone(),
            value: text.into(),
            ..Raw::default()
        })
    }

    /// Adds a file that the returned nodes name by its path, such as the
    /// image of an `image` node. The renderer puts it where its format
    /// needs it.
    pub fn file(&mut self, file: FileEntry) {
        self.files.push(file);
    }

    /// Adds a file the drawing depends on (absolute, or relative to the
    /// project's directory): the page is rendered again when it changes.
    pub fn depends_on(&mut self, path: impl Into<String>) {
        self.dependencies.push(path.into());
    }

    /// Reports a problem.
    pub fn diagnostic(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }
}

/// The object-safe version of [`Draw`].
pub(crate) trait DynDraw: Send + Sync {
    fn draw<'a>(
        &'a self,
        node: &'a Custom,
        out: &'a mut Drawing,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<Option<Vec<Node>>>>;
}

impl<T: Draw> DynDraw for T {
    fn draw<'a>(
        &'a self,
        node: &'a Custom,
        out: &'a mut Drawing,
        ctx: &'a Context,
    ) -> BoxFuture<'a, PluginResult<Option<Vec<Node>>>> {
        Box::pin(Draw::draw(self, node, out, ctx))
    }
}

/// A kind a plugin draws.
pub(crate) struct Registered {
    /// `custom:<kind>`.
    pub(crate) kind: String,
    pub(crate) markups: Vec<String>,
    pub(crate) handler: Box<dyn DynDraw>,
}

/// Answers a `draw` request with the handlers of `draws`.
pub(crate) async fn answer(
    draws: &[Registered],
    params: DrawParams,
    ctx: &Context,
) -> PluginResult<DrawResult> {
    let mut out = Drawing {
        format: params.format,
        source: params.source,
        files: Vec::new(),
        diagnostics: Vec::new(),
        dependencies: Vec::new(),
    };
    let mut drawn = Vec::with_capacity(params.nodes.len());
    for node in &params.nodes {
        let kind = node.kind();
        let handler = draws
            .iter()
            .find(|d| d.kind == kind && d.markups.contains(&out.format.markup));
        drawn.push(match (handler, node) {
            (Some(d), Node::Custom(node)) => d.handler.draw(node, &mut out, ctx).await?,
            _ => None,
        });
    }
    Ok(DrawResult {
        drawn,
        files: out.files,
        diagnostics: out.diagnostics,
        dependencies: out.dependencies,
    })
}

/// How deep what plugins draw may nest before [`in_rounds`] gives up.
pub const MAX_ROUNDS: usize = 32;

/// How many nodes to draw the answers of one `host/render` may bring in.
const MAX_BROUGHT: usize = 100_000;

/// The kind of the nodes that hold the place of those taken out.
const PLACE: &str = "\0drawn";

/// Takes the outermost nodes that `wanted` picks out of `nodes` into
/// `taken`, in document order, leaving a mark in the place of each.
fn take(nodes: &mut [Node], wanted: &dyn Fn(&str) -> bool, taken: &mut Vec<Node>) {
    for node in nodes {
        if matches!(node, Node::Custom(_)) && wanted(&node.kind()) {
            let place = Node::Custom(Custom {
                kind: PLACE.into(),
                ..Custom::default()
            });
            taken.push(std::mem::replace(node, place));
        } else if let Some(children) = node.children_mut() {
            take(children, wanted, taken);
        }
    }
}

/// Puts `lists` in the places [`take`] left in `nodes`, in order.
fn put_back(nodes: &mut Vec<Node>, lists: &mut impl Iterator<Item = Vec<Node>>) {
    for mut node in std::mem::take(nodes) {
        if matches!(&node, Node::Custom(c) if c.kind == PLACE) {
            nodes.extend(lists.next().unwrap_or_default());
            continue;
        }
        if let Some(children) = node.children_mut() {
            put_back(children, lists);
        }
        nodes.push(node);
    }
}

/// Answers a `host/render` request: what the host does, and the
/// [`testing`](crate::testing) contexts. `drawer` is which plugin draws a
/// kind, and `call` sends one a `draw` request. Each round draws what the
/// one before brought, with one request for each plugin, until nothing is
/// left to draw. Every node gets an answer: one that its plugin does not
/// draw is there itself, with what is in it drawn.
pub async fn in_rounds<F, Fut>(
    params: HostRenderParams,
    drawer: impl Fn(&str) -> Option<usize>,
    call: F,
) -> Result<DrawResult, String>
where
    F: Fn(usize, DrawParams) -> Fut,
    Fut: Future<Output = Result<DrawResult, String>>,
{
    let wanted = |kind: &str| drawer(kind).is_some() && !params.keep.iter().any(|k| k == kind);
    let mut out = DrawResult::default();
    // The lists of each round, with the places that the next one fills.
    let mut rounds: Vec<Vec<Vec<Node>>> =
        vec![params.nodes.into_iter().map(|node| vec![node]).collect()];
    // The nodes each round left alone, for the places they came from:
    // their lists hold their children until everything is put back.
    let mut left: Vec<Vec<Option<Node>>> = vec![vec![None; rounds[0].len()]];
    let mut brought = 0;
    loop {
        let mut taken = Vec::new();
        for list in rounds.last_mut().into_iter().flatten() {
            take(list, &wanted, &mut taken);
        }
        if taken.is_empty() {
            break;
        }
        if rounds.len() > MAX_ROUNDS {
            return Err(format!(
                "what stands for `{}` nodes holds more nodes to draw after {MAX_ROUNDS} rounds",
                taken[0].kind()
            ));
        }
        // The first round has the page's own nodes.
        if rounds.len() > 1 {
            brought += taken.len();
        }
        if brought > MAX_BROUGHT {
            return Err(format!(
                "what stands for nodes holds more than {MAX_BROUGHT} nodes to draw, `{}` among them",
                taken[0].kind()
            ));
        }
        let mut by_plugin: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, node) in taken.iter().enumerate() {
            if let Some(plugin) = drawer(&node.kind()) {
                by_plugin.entry(plugin).or_default().push(i);
            }
        }
        let mut answers: Vec<Option<Vec<Node>>> = vec![None; taken.len()];
        for (plugin, indices) in by_plugin {
            let request = DrawParams {
                format: params.format.clone(),
                source: params.source.clone(),
                nodes: indices.iter().map(|&i| taken[i].clone()).collect(),
            };
            let result = call(plugin, request).await?;
            if result.drawn.len() != indices.len() {
                return Err(format!(
                    "the plugin that draws `{}` answered for {} of {} nodes",
                    taken[indices[0]].kind(),
                    result.drawn.len(),
                    indices.len()
                ));
            }
            for (i, answer) in indices.into_iter().zip(result.drawn) {
                answers[i] = answer;
            }
            out.files.extend(result.files);
            out.diagnostics.extend(result.diagnostics);
            out.dependencies.extend(result.dependencies);
        }
        let mut lists = Vec::with_capacity(taken.len());
        let mut kept = Vec::with_capacity(taken.len());
        for (mut node, answer) in taken.into_iter().zip(answers) {
            match answer {
                Some(list) => {
                    lists.push(list);
                    kept.push(None);
                }
                None => {
                    lists.push(node.children_mut().map(std::mem::take).unwrap_or_default());
                    kept.push(Some(node));
                }
            }
        }
        rounds.push(lists);
        left.push(kept);
    }
    // From the last round back to the first, each fills the places of the
    // one before.
    let mut inner: Vec<Vec<Node>> = Vec::new();
    while let (Some(mut lists), Some(kept)) = (rounds.pop(), left.pop()) {
        let mut fill = inner.into_iter();
        for list in &mut lists {
            put_back(list, &mut fill);
        }
        inner = lists
            .into_iter()
            .zip(kept)
            .map(|(list, kept)| match kept {
                Some(mut node) => {
                    if let Some(children) = node.children_mut() {
                        *children = list;
                    }
                    vec![node]
                }
                None => list,
            })
            .collect();
    }
    out.drawn = inner.into_iter().map(Some).collect();
    Ok(out)
}

/// Has the nodes in `nodes` whose kinds are in `drawn`, but not in `keep`,
/// drawn through the host, and puts what stands for them in their place.
/// Returns what the drawings add, without nodes.
pub(crate) async fn replace(
    nodes: &mut Vec<Node>,
    source: &str,
    drawn: &[String],
    keep: Vec<String>,
    format: &FormatInfo,
    ctx: &Context,
) -> PluginResult<DrawResult> {
    let wanted = |kind: &str| drawn.iter().any(|k| k == kind) && !keep.iter().any(|k| k == kind);
    let mut taken = Vec::new();
    take(nodes, &wanted, &mut taken);
    if taken.is_empty() {
        return Ok(DrawResult::default());
    }
    let mut result = ctx
        .host_render(HostRenderParams {
            format: format.clone(),
            source: source.to_owned(),
            nodes: taken.clone(),
            keep,
        })
        .await?;
    if result.drawn.len() != taken.len() {
        return Err(PluginError::new(format!(
            "the host answered for {} of {} nodes to draw",
            result.drawn.len(),
            taken.len()
        )));
    }
    let lists: Vec<Vec<Node>> = std::mem::take(&mut result.drawn)
        .into_iter()
        .zip(taken)
        .map(|(list, node)| list.unwrap_or_else(|| vec![node]))
        .collect();
    put_back(nodes, &mut lists.into_iter());
    Ok(result)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::sync::{Arc, Mutex};

    use lsdocs_protocol::doctree::{Document, Link, List, ListItem, Paragraph, text};
    use lsdocs_protocol::{
        Defines, FileContent, InitializeParams, InitializedParams, NodeDefinition, RenderFormat,
        RenderParams, RenderResult,
    };

    use super::*;
    use crate::{Event, EventSink, Plugin, Renderer, testing};

    /// Draws `custom:x` as its children in brackets, `custom:none` not at
    /// all.
    struct Brackets;
    impl Draw for Brackets {
        async fn draw(
            &self,
            node: &Custom,
            out: &mut Drawing,
            ctx: &Context,
        ) -> PluginResult<Option<Vec<Node>>> {
            assert_eq!(ctx.format()?, out.format());
            if node.kind == "none" {
                return Ok(None);
            }
            out.depends_on("x.svg");
            out.file(FileEntry::new(
                "_x/x.svg",
                FileContent::Bytes(b"<svg/>".to_vec()),
            ));
            out.diagnostic(Diagnostic {
                message: format!("drew in {}", out.source()),
                ..Diagnostic::default()
            });
            let mut nodes = vec![out.raw("[")];
            nodes.extend(node.children.iter().cloned());
            nodes.push(out.raw("]"));
            Ok(Some(nodes))
        }
    }

    fn drawer() -> Plugin {
        Plugin::new("drawer", "0")
            .defines(|_| Defines {
                nodes: ["custom:x", "custom:none"]
                    .map(|name| NodeDefinition {
                        name: name.into(),
                        ..NodeDefinition::default()
                    })
                    .to_vec(),
                ..Defines::default()
            })
            .draw("x", &["html"], Brackets)
            .draw("none", &["html"], Brackets)
    }

    /// A page's nodes, and the paths of the files they name.
    type Page = (Vec<Node>, Vec<String>);

    /// Keeps the page and the files it got.
    #[derive(Clone, Default)]
    struct Seen {
        keeps: Vec<String>,
        pages: Arc<Mutex<Vec<Page>>>,
    }
    impl Renderer for Seen {
        fn formats(&self) -> Vec<RenderFormat> {
            vec!["html".into()]
        }
        fn draws_itself(&self, _ctx: &Context) -> Vec<String> {
            self.keeps.clone()
        }
        async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
            let files = ctx.drawn_files().iter().map(|f| f.path.clone()).collect();
            self.pages
                .lock()
                .unwrap()
                .push((params.document.children, files));
            Ok(RenderResult::default())
        }
    }

    fn custom(kind: &str, children: Vec<Node>) -> Node {
        Node::Custom(Custom {
            kind: kind.into(),
            children,
            ..Custom::default()
        })
    }

    fn raw(value: &str) -> Node {
        Node::Raw(Raw {
            format: "html".into(),
            value: value.into(),
            ..Raw::default()
        })
    }

    fn paragraph(children: Vec<Node>) -> Node {
        Node::Paragraph(Paragraph {
            children,
            ..Paragraph::default()
        })
    }

    fn params(children: Vec<Node>) -> RenderParams {
        let mut document = Document::new("a.md");
        document.children = children;
        RenderParams {
            document,
            ..RenderParams::default()
        }
    }

    /// Renders `children` with [`drawer`] and returns what the renderer
    /// got, and its result.
    async fn rendered(
        keeps: &[&str],
        children: Vec<Node>,
    ) -> (Vec<Node>, Vec<String>, RenderResult) {
        let seen = Seen {
            keeps: keeps.iter().map(|&k| k.into()).collect(),
            ..Seen::default()
        };
        let plugin = Plugin::new("r", "0").renderer(seen.clone());
        let setup = testing::setup(&plugin, InitializeParams::default());
        let ctx = testing::context_with_plugins(&plugin, &setup, vec![drawer()]);
        let result = plugin.render(params(children), &ctx).await.unwrap();
        let (nodes, files) = seen.pages.lock().unwrap().remove(0);
        (nodes, files, result)
    }

    /// A host that records what it is asked and answers with `answer`.
    struct Host {
        asked: Mutex<Vec<HostRenderParams>>,
        answer: fn(&HostRenderParams) -> DrawResult,
    }
    impl EventSink for Host {
        fn send(&self, _event: Event) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn render(&self, params: HostRenderParams) -> BoxFuture<'_, Result<DrawResult, String>> {
            let result = (self.answer)(&params);
            self.asked.lock().unwrap().push(params);
            Box::pin(async { Ok(result) })
        }
    }

    /// Renders `children` against a [`Host`].
    async fn asked(
        children: Vec<Node>,
        answer: fn(&HostRenderParams) -> DrawResult,
    ) -> (PluginResult<RenderResult>, Vec<HostRenderParams>, Vec<Node>) {
        let seen = Seen::default();
        let plugin = Plugin::new("r", "0").renderer(seen.clone());
        let host = Arc::new(Host {
            asked: Mutex::default(),
            answer,
        });
        let setup = testing::setup(&plugin, InitializeParams::default());
        let ctx = Context::new(host.clone(), &setup);
        plugin.initialized(
            InitializedParams {
                drawn: [("html".to_owned(), vec!["custom:x".to_owned()])].into(),
                ..InitializedParams::default()
            },
            &ctx,
        );
        let result = plugin.render(params(children), &ctx).await;
        let nodes = seen
            .pages
            .lock()
            .unwrap()
            .pop()
            .map(|p| p.0)
            .unwrap_or_default();
        let asked = std::mem::take(&mut *host.asked.lock().unwrap());
        (result, asked, nodes)
    }

    /// `[0]`, `[1]`, ... for the nodes asked for.
    fn numbered(params: &HostRenderParams) -> DrawResult {
        DrawResult {
            drawn: (0..params.nodes.len())
                .map(|i| Some(vec![raw(&format!("[{i}]")), raw("!")]))
                .collect(),
            ..DrawResult::default()
        }
    }

    #[tokio::test]
    async fn a_page_is_one_request() {
        let list = |children| {
            Node::List(List {
                children: vec![Node::ListItem(ListItem {
                    children,
                    ..ListItem::default()
                })],
                ..List::default()
            })
        };
        let x = |t: &str| custom("x", vec![text(t)]);
        let page = vec![
            paragraph(vec![text("a"), x("1"), text("b")]),
            list(vec![x("2")]),
            x("3"),
        ];
        let (result, asked, nodes) = asked(page, numbered).await;
        result.unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].source, "a.md");
        assert_eq!(asked[0].nodes, [x("1"), x("2"), x("3")]);
        assert_eq!(
            nodes,
            [
                paragraph(vec![text("a"), raw("[0]"), raw("!"), text("b")]),
                list(vec![raw("[1]"), raw("!")]),
                raw("[2]"),
                raw("!"),
            ]
        );
    }

    #[tokio::test]
    async fn the_outermost_node_is_sent() {
        let page = vec![custom("x", vec![custom("x", vec![text("in")])])];
        let (_, asked, _) = asked(page.clone(), numbered).await;
        assert_eq!(asked[0].nodes, page);
        // The rounds draw the inner one.
        let (nodes, ..) = rendered(&[], page).await;
        assert_eq!(nodes, [raw("["), raw("["), text("in"), raw("]"), raw("]")]);
    }

    #[tokio::test]
    async fn no_request_without_drawn_nodes() {
        let page = vec![paragraph(vec![text("a")]), custom("other", vec![])];
        let (result, asked, nodes) = asked(page.clone(), numbered).await;
        result.unwrap();
        assert!(asked.is_empty());
        assert_eq!(nodes, page);
    }

    #[tokio::test]
    async fn a_renderer_keeps_its_own() {
        // Also within what another node is drawn as.
        let kept = || custom("none", vec![custom("x", vec![text("a")])]);
        let (nodes, ..) = rendered(&["custom:none"], vec![custom("x", vec![kept()])]).await;
        let [_, Node::Custom(none), _] = nodes.as_slice() else {
            panic!("{nodes:?}");
        };
        assert_eq!(none.kind, "none");
        assert_eq!(none.children, [raw("["), text("a"), raw("]")]);
        let (nodes, ..) = rendered(&["custom:x"], vec![custom("x", vec![text("a")])]).await;
        assert_eq!(nodes, [custom("x", vec![text("a")])]);
    }

    #[tokio::test]
    async fn null_leaves_the_node() {
        let page = vec![custom("none", vec![text("a"), custom("x", vec![])])];
        let (nodes, ..) = rendered(&[], page).await;
        // What is in it is drawn all the same.
        assert_eq!(nodes, [custom("none", vec![text("a"), raw("["), raw("]")])]);
    }

    #[tokio::test]
    async fn a_short_answer_is_an_error() {
        let page = vec![custom("x", vec![])];
        let (result, ..) = asked(page, |_| DrawResult::default()).await;
        let err = result.unwrap_err();
        assert!(err.message().contains("0 of 1"), "{err}");
    }

    #[tokio::test]
    async fn what_drawing_read_is_kept() {
        let (_, files, result) = rendered(&[], vec![custom("x", vec![])]).await;
        assert_eq!(files, ["_x/x.svg"]);
        assert_eq!(result.dependencies, ["x.svg"]);
        assert_eq!(result.diagnostics[0].message, "drew in a.md");
    }

    #[tokio::test]
    async fn a_node_drawn_as_itself_is_an_error() {
        let params = HostRenderParams {
            nodes: vec![custom("x", vec![])],
            ..HostRenderParams::default()
        };
        let err = in_rounds(
            params,
            |kind| (kind == "custom:x").then_some(0),
            |_, params| async move {
                Ok(DrawResult {
                    drawn: params.nodes.into_iter().map(|n| Some(vec![n])).collect(),
                    ..DrawResult::default()
                })
            },
        )
        .await
        .unwrap_err();
        assert!(err.contains("custom:x"), "{err}");
    }

    /// Two in the place of one, each round: it stops long before they are
    /// as many as 32 rounds make.
    #[tokio::test]
    async fn nodes_that_multiply_are_an_error() {
        let asked = Mutex::new(0);
        let params = HostRenderParams {
            nodes: vec![custom("x", vec![])],
            ..HostRenderParams::default()
        };
        let err = in_rounds(
            params,
            |kind| (kind == "custom:x").then_some(0),
            |_, params| {
                *asked.lock().unwrap() += params.nodes.len();
                async move {
                    Ok(DrawResult {
                        drawn: params
                            .nodes
                            .into_iter()
                            .map(|n| Some(vec![n.clone(), n]))
                            .collect(),
                        ..DrawResult::default()
                    })
                }
            },
        )
        .await
        .unwrap_err();
        assert!(err.contains("custom:x"), "{err}");
        assert!(*asked.lock().unwrap() <= MAX_BROUGHT + 1);
    }

    #[tokio::test]
    async fn a_link_within_is_the_renderers() {
        let link = Node::Link(Link {
            url: "b.md".into(),
            children: vec![text("b")],
            ..Link::default()
        });
        let (nodes, ..) = rendered(&[], vec![custom("x", vec![link.clone()])]).await;
        assert_eq!(nodes, [raw("["), link, raw("]")]);
    }

    #[test]
    fn drawing_needs_a_definition() {
        let setup = |p: Plugin| p.setup(&InitializeParams::default()).map(|_| ());
        let err = setup(Plugin::new("p", "0").draw("x", &["html"], Brackets)).unwrap_err();
        assert!(err.contains("custom:x"), "{err}");
        let err = setup(drawer().draw("x", &["html"], Brackets)).unwrap_err();
        assert!(err.contains("twice"), "{err}");
        setup(drawer().draw("x", &["typst"], Brackets)).unwrap();
    }

    #[test]
    fn what_is_drawn_is_declared() {
        let plugin = drawer().draw("x", &["typst"], Brackets);
        let setup = testing::setup(&plugin, InitializeParams::default());
        let nodes = plugin.capabilities_for(&setup).defines.nodes;
        assert_eq!(nodes[0].draws, ["html", "typst"]);
    }

    /// A plugin that renders and draws gets its `draw` while it waits for
    /// `host/render`, also if it takes one request at a time.
    #[tokio::test]
    async fn a_plugin_draws_while_it_renders() {
        use lsdocs_protocol::{notification, request};
        use lsdocs_rpc::{Options, Peer, Router, transport};

        let seen = Seen::default();
        let plugin = drawer().renderer(seen.clone()).max_concurrency(1);
        let (host_side, plugin_side) = transport::memory();
        let server = tokio::spawn(crate::serve_on(plugin, plugin_side));
        let router = Router::new().request::<request::HostRender, _, _>(
            |params: HostRenderParams, peer: Peer| async move {
                let result = in_rounds(
                    params,
                    |kind| (kind == "custom:x").then_some(0),
                    |_, params| {
                        let peer = peer.clone();
                        async move {
                            peer.request::<request::Draw>(&params)
                                .await
                                .map_err(|e| e.to_string())
                        }
                    },
                );
                result.await.map_err(lsdocs_rpc::RpcError::internal)
            },
        );
        let (host, connection) = lsdocs_rpc::connect(host_side, router, Options::default());
        let client = tokio::spawn(connection.run());
        let params = InitializeParams {
            protocol_version: lsdocs_protocol::PROTOCOL_VERSION.into(),
            ..InitializeParams::default()
        };
        host.request::<request::Initialize>(&params).await.unwrap();
        let initialized = InitializedParams {
            drawn: [("html".to_owned(), vec!["custom:x".to_owned()])].into(),
            ..InitializedParams::default()
        };
        host.notify::<notification::Initialized>(&initialized)
            .await
            .unwrap();
        let page = self::params(vec![custom("x", vec![text("a")])]);
        let rendered = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            host.request::<request::Render>(&page),
        );
        rendered
            .await
            .expect("the plugin waits for itself")
            .unwrap();
        assert_eq!(
            seen.pages.lock().unwrap()[0].0,
            [raw("["), text("a"), raw("]")]
        );
        host.request::<request::Shutdown>(&()).await.unwrap();
        host.notify::<notification::Exit>(&()).await.unwrap();
        server.await.unwrap().unwrap();
        drop(host);
        let _ = client.await;
    }
}

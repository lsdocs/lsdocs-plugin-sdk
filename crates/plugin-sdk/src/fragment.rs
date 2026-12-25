//! Fragments: text parsed as a piece of a document (see "Fragments" in
//! `spec/wire.md`).
//!
//! A parser answering a request with a [`Fragment`] calls [`finish`] on
//! its result. A plugin that asks for one ([`Context::host_parse`]) and
//! inserts the nodes into its own document fixes their spans up with
//! [`shift_spans`] (the text is a contiguous slice of its source),
//! [`spans_to_origin`] and [`move_spans`] (it is from another file, such as
//! a doc comment) or [`pin_spans`] (neither, e.g. it was de-indented), and
//! renumbers its section titles with [`nest_sections`]. [`move_spans`]
//! alone is for nodes from a whole document put into another.
//!
//! [`Context::host_parse`]: crate::Context::host_parse

use lsdocs_protocol::doctree::{Document, Heading, Node, Span};
use lsdocs_protocol::{Fragment, FragmentContext, Origin, OriginSpan, ParseParams, ParseResult};

/// Makes a parser's `result` for `params` what a fragment request asks
/// for. Without a fragment or origin, returns it unchanged.
///
/// - An inline fragment that parsed to one paragraph becomes that
///   paragraph's children. (Anything else is left as blocks.)
/// - With an `origin`, diagnostics about the text (whose `source` is the
///   request's `source`, or none) name `origin.source`, and their spans are
///   shifted by `origin.offset` (their fixes' edits too), or mapped
///   through `origin.spans` (their fixes dropped). Those whose span is in
///   another file ([`Span::source`]) stay. Node spans stay relative to the
///   text.
/// - A fragment's node loses a span in another file, as the caller does
///   not read the document's `sources`.
pub fn finish(params: &ParseParams, mut result: ParseResult) -> ParseResult {
    if let Some(Fragment {
        context: FragmentContext::Inline,
        ..
    }) = &params.fragment
        && let [Node::Paragraph(_)] = result.document.children.as_slice()
        && let Some(Node::Paragraph(paragraph)) = result.document.children.pop()
    {
        result.document.children = paragraph.children;
    }
    if params.fragment.is_some() {
        each_span(&mut result.document.children, &mut |span| {
            *span = span.filter(|s| s.source.is_none());
        });
    }
    if let Some(origin) = &params.origin {
        apply_origin(&params.source, &params.text, origin, &mut result);
    }
    result
}

fn apply_origin(source: &str, text: &str, origin: &Origin, result: &mut ParseResult) {
    for d in &mut result.diagnostics {
        let elsewhere = d.span.is_some_and(|s| s.source.is_some());
        if !elsewhere && d.source.as_deref().is_none_or(|s| s == source) {
            d.source = Some(origin.source.clone());
            d.span = d.span.and_then(|s| map_span(text, origin, s));
            if origin.spans.is_empty() {
                for edit in d.fixes.iter_mut().flat_map(|f| &mut f.edits) {
                    edit.span = shift(edit.span, origin.offset);
                }
            } else {
                // Edits would need the stripped markers back: dropped.
                d.fixes.clear();
            }
        }
    }
}

/// Maps byte offset `at` of fragment `text` into its source through
/// `spans` (see [`Origin::spans`]); `end` says whether `at` ends a span
/// rather than starting one. A start maps through the pair whose `text`
/// holds it (`text.start <= at < text.end`), an end through the pair it
/// ends in (`text.start < at <= text.end`): by its distance from
/// `text.start` where the pair's two spans have the same length, else to
/// `source.start` (a start) or `source.end` (an end; an empty span at a
/// pair's start maps to its `source.start`). An end in no pair, with only
/// whitespace in `text` between it and the pair before it (a paragraph's
/// line break), maps to that pair's `source.end`. `None` otherwise.
pub fn map_offset(text: &str, spans: &[OriginSpan], at: u32, end: bool) -> Option<u32> {
    let holds = |p: &&OriginSpan| {
        if end {
            p.text.start < at && at <= p.text.end
        } else {
            p.text.start <= at && at < p.text.end
        }
    };
    // An end that ends no pair may be an empty span at a pair's start.
    let pair = spans
        .iter()
        .find(holds)
        .or_else(|| spans.iter().find(|p| end && p.text.start == at));
    if let Some(pair) = pair {
        let same = pair.text.end - pair.text.start == pair.source.end - pair.source.start;
        return Some(if same {
            pair.source.start + (at - pair.text.start)
        } else if end && at == pair.text.end {
            pair.source.end
        } else {
            pair.source.start
        });
    }
    let before = spans.iter().rfind(|p| end && p.text.end <= at)?;
    let between = usize::try_from(before.text.end).ok()?..usize::try_from(at).ok()?;
    let between = text.get(between)?;
    between.trim().is_empty().then_some(before.source.end)
}

/// Adds `offset` to every span in `nodes`, recursively: for nodes parsed
/// from text found at `offset` in the source they are inserted into. Those
/// in another file stay.
pub fn shift_spans(nodes: &mut [Node], offset: u32) {
    each_span(nodes, &mut |span| *span = span.map(|s| shift(s, offset)));
}

/// Makes the spans of `nodes`, parsed from the fragment `text`, places in
/// the file of its `origin` (a doc comment's source file, say). One of no
/// known place there is dropped. To insert the nodes into a document,
/// [`move_spans`] then names the file: `from` is
/// `Document::new(origin.source)`.
pub fn spans_to_origin(nodes: &mut [Node], text: &str, origin: &Origin) {
    each_span(nodes, &mut |own| {
        *own = own.and_then(|span| map_span(text, origin, span));
    });
}

/// Makes the spans of `nodes`, taken out of the document `from`, places in
/// the same files for `into`, the document they are inserted into: the
/// files are added to its `sources`. A span in a file `from` does not list
/// is dropped. Call it once: the spans are then `into`'s.
pub fn move_spans(nodes: &mut [Node], from: &Document, into: &mut Document) {
    each_span(nodes, &mut |own| {
        *own = own.and_then(|span| {
            let file = from.source_of(span)?;
            let own = Span::new(span.start, span.end);
            Some(if file == into.source {
                own
            } else {
                own.in_source(into.add_source(file))
            })
        });
    });
}

/// Calls `change` with every span in `nodes`, recursively.
fn each_span(nodes: &mut [Node], change: &mut impl FnMut(&mut Option<Span>)) {
    for node in nodes {
        change(node.span_mut());
        if let Some(children) = node.children_mut() {
            each_span(children, change);
        }
    }
}

/// Sets every span in `nodes` to `span`, recursively: for nodes parsed
/// from text that is not a slice of the source they are inserted into
/// (such as an included file), which all point at the place that brought
/// the text in. Nodes without a span keep none.
pub fn pin_spans(nodes: &mut [Node], span: Option<Span>) {
    each_span(nodes, &mut |own| *own = own.and(span));
}

/// Renumbers the section titles in `nodes`, recursively, for nodes
/// inserted under a section whose title is at level `enclosing` (0 at the
/// document's top level): the fragment's highest section title becomes
/// level `enclosing + 1`, the others keep their distance from it, and none
/// goes past 6. A fragment's parser numbers its titles as in a document of
/// its own, from 1. Headings that are not section titles keep their level.
pub fn nest_sections(nodes: &mut [Node], enclosing: u8) {
    let Some(top) = nodes.iter().filter_map(title_level).min() else {
        return;
    };
    let target = enclosing.saturating_add(1);
    renumber(nodes, i16::from(target) - i16::from(top));
}

/// The level of `node`'s title, if it is a section with one.
fn title_level(node: &Node) -> Option<u8> {
    match node {
        Node::Section(section) => match section.children.first() {
            Some(Node::Heading(Heading { level, .. })) => Some(*level),
            _ => None,
        },
        _ => None,
    }
}

fn renumber(nodes: &mut [Node], by: i16) {
    for node in nodes {
        if let Node::Section(section) = node {
            if let Some(Node::Heading(heading)) = section.children.first_mut() {
                let level = (i16::from(heading.level) + by).clamp(1, 6);
                heading.level = u8::try_from(level).unwrap_or(6);
            }
            renumber(&mut section.children, by);
        } else if let Some(children) = node.children_mut() {
            renumber(children, by);
        }
    }
}

/// Where `span` of the fragment `text` is in the file of its `origin`.
fn map_span(text: &str, origin: &Origin, span: Span) -> Option<Span> {
    if origin.spans.is_empty() {
        return Some(shift(span, origin.offset));
    }
    let start = map_offset(text, &origin.spans, span.start, false)?;
    let end = map_offset(text, &origin.spans, span.end, true)?;
    Some(Span::new(start, end.max(start)))
}

/// `span` moved by `offset`, unless it is in another file.
fn shift(span: Span, offset: u32) -> Span {
    if span.source.is_some() {
        return span;
    }
    Span::new(
        span.start.saturating_add(offset),
        span.end.saturating_add(offset),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use lsdocs_protocol::doctree::{CodeBlock, Emphasis, Paragraph, text};
    use lsdocs_protocol::{Diagnostic, OriginSpan, Severity};

    fn paragraph(span: (u32, u32), children: Vec<Node>) -> Node {
        Paragraph {
            span: Some(Span::new(span.0, span.1)),
            children,
        }
        .into()
    }

    fn emphasis(span: (u32, u32)) -> Node {
        Emphasis {
            span: Some(Span::new(span.0, span.1)),
            children: vec![text("b")],
        }
        .into()
    }

    fn result(children: Vec<Node>, diagnostics: Vec<Diagnostic>) -> ParseResult {
        let mut document = Document::new("page.md");
        document.children = children;
        ParseResult {
            document,
            diagnostics,
            dependencies: Vec::new(),
        }
    }

    fn warning(source: Option<&str>, span: Option<(u32, u32)>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            message: "w".into(),
            source: source.map(Into::into),
            span: span.map(|(s, e)| Span::new(s, e)),
            code: None,
            ..Diagnostic::default()
        }
    }

    fn params(fragment: Option<FragmentContext>, origin: Option<(&str, u32)>) -> ParseParams {
        ParseParams {
            source: "page.md".into(),
            text: "a *b*".into(),
            fragment: fragment.map(|context| Fragment {
                context,
                ..Fragment::default()
            }),
            origin: origin.map(|(source, offset)| Origin {
                source: source.into(),
                offset,
                ..Origin::default()
            }),
            ..ParseParams::default()
        }
    }

    /// A text span and the source span it maps to.
    type Pair = ((u32, u32), (u32, u32));

    fn pairs(pairs: &[Pair]) -> Vec<OriginSpan> {
        pairs
            .iter()
            .map(|&((ts, te), (ss, se))| OriginSpan {
                text: Span::new(ts, te),
                source: Span::new(ss, se),
            })
            .collect()
    }

    /// A 5-byte token standing for the 12 bytes of `{@link Foo}`.
    fn token_spans() -> Vec<OriginSpan> {
        pairs(&[((0, 3), (10, 13)), ((3, 8), (13, 25)), ((8, 10), (25, 27))])
    }

    #[test]
    fn maps_through_equal_spans() {
        let spans = pairs(&[((0, 4), (100, 104)), ((5, 9), (200, 204))]);
        assert_eq!(map_offset("abcd\nefgh", &spans, 6, false), Some(201));
        assert_eq!(map_offset("abcd\nefgh", &spans, 9, true), Some(204));
    }

    #[test]
    fn token_maps_to_the_whole_construct() {
        let spans = token_spans();
        assert_eq!(map_offset("abcTOKENxy", &spans, 4, false), Some(13));
        assert_eq!(map_offset("abcTOKENxy", &spans, 8, true), Some(25));
        assert_eq!(map_offset("abcTOKENxy", &spans, 9, false), Some(26));
    }

    #[test]
    fn offset_in_no_span_is_unmapped() {
        let spans = pairs(&[((0, 2), (0, 2)), ((4, 6), (10, 12))]);
        assert_eq!(map_offset("ab\n\ncd", &spans, 3, false), None);
    }

    #[test]
    fn trailing_whitespace_maps_to_the_last_end() {
        let spans = pairs(&[((0, 2), (50, 52))]);
        assert_eq!(map_offset("ab\n  ", &spans, 5, true), Some(52));
        assert_eq!(map_offset("ab\n x", &spans, 5, true), None);
    }

    #[test]
    fn empty_span_at_the_start_maps() {
        let spans = pairs(&[((0, 2), (40, 42))]);
        assert_eq!(map_offset("ab", &spans, 0, false), Some(40));
        assert_eq!(map_offset("ab", &spans, 0, true), Some(40));
    }

    #[test]
    fn crlf_source_lines_map() {
        // The source is "ab\r\ncd"; the extractor dropped the `\r`.
        let spans = pairs(&[((0, 2), (0, 2)), ((3, 5), (4, 6))]);
        assert_eq!(map_offset("ab\ncd", &spans, 3, false), Some(4));
        assert_eq!(map_offset("ab\ncd", &spans, 5, true), Some(6));
    }

    #[test]
    fn finish_maps_a_diagnostic_on_a_token() {
        let mut d = warning(Some("page.md"), Some((4, 8)));
        d.fixes = vec![lsdocs_protocol::Fix::default()];
        let mut p = params(None, Some(("/src/m.ts", 0)));
        p.text = "abcTOKENxy".into();
        if let Some(origin) = &mut p.origin {
            origin.spans = token_spans();
        }
        let done = finish(&p, result(vec![], vec![d]));
        assert_eq!(done.diagnostics[0].span, Some(Span::new(13, 25)));
        assert_eq!(done.diagnostics[0].source.as_deref(), Some("/src/m.ts"));
        assert!(done.diagnostics[0].fixes.is_empty());
    }

    #[test]
    fn whole_documents_are_unchanged() {
        let before = result(
            vec![paragraph((0, 5), vec![text("a")])],
            vec![warning(Some("page.md"), Some((0, 1)))],
        );
        assert_eq!(finish(&params(None, None), before.clone()), before);
    }

    #[test]
    fn inline_fragments_unwrap_one_paragraph() {
        let inline = Some(FragmentContext::Inline);
        let one = result(
            vec![paragraph((0, 5), vec![text("a "), emphasis((2, 5))])],
            vec![],
        );
        let done = finish(&params(inline, None), one);
        assert_eq!(done.document.children, vec![text("a "), emphasis((2, 5))]);

        let two = result(
            vec![paragraph((0, 1), vec![]), paragraph((2, 3), vec![])],
            vec![],
        );
        assert_eq!(finish(&params(inline, None), two.clone()), two);

        let block = Some(FragmentContext::Block);
        let kept = result(vec![paragraph((0, 5), vec![text("a")])], vec![]);
        assert_eq!(finish(&params(block, None), kept.clone()), kept);
    }

    #[test]
    fn a_dialect_preset_changes_no_result() {
        let mut params = params(Some(FragmentContext::Inline), None);
        if let Some(fragment) = &mut params.fragment {
            fragment.dialect_preset = Some("doxygen".into());
        }
        let one = result(vec![paragraph((0, 5), vec![text("a")])], vec![]);
        assert_eq!(finish(&params, one).document.children, vec![text("a")]);
    }

    #[test]
    fn origin_moves_diagnostics_about_the_text() {
        let before = result(
            vec![paragraph((0, 5), vec![])],
            vec![
                warning(Some("page.md"), Some((2, 5))),
                warning(None, None),
                warning(Some("other.rst"), Some((1, 2))),
            ],
        );
        let done = finish(&params(None, Some(("/src/lib.rs", 100))), before);
        assert_eq!(
            done.diagnostics,
            vec![
                warning(Some("/src/lib.rs"), Some((102, 105))),
                warning(Some("/src/lib.rs"), None),
                warning(Some("other.rst"), Some((1, 2))),
            ]
        );
        // Node spans stay relative to the text.
        assert_eq!(done.document.children, vec![paragraph((0, 5), vec![])]);
    }

    #[test]
    fn origin_moves_fix_edits_too() {
        let fixed = |at: (u32, u32)| lsdocs_protocol::Fix {
            message: "f".into(),
            edits: vec![lsdocs_protocol::TextEdit {
                span: Span::new(at.0, at.1),
                text: String::new(),
            }],
            safe: true,
        };
        let mut d = warning(Some("page.md"), Some((2, 5)));
        d.fixes = vec![fixed((3, 4))];
        let done = finish(
            &params(None, Some(("/src/lib.rs", 100))),
            result(vec![], vec![d]),
        );
        assert_eq!(done.diagnostics[0].fixes, vec![fixed((103, 104))]);
    }

    fn section(level: u8, mut children: Vec<Node>) -> Node {
        children.insert(
            0,
            Heading {
                span: None,
                level,
                id: None,
                children: vec![text("t")],
            }
            .into(),
        );
        lsdocs_protocol::doctree::Section {
            span: None,
            id: None,
            children,
        }
        .into()
    }

    fn levels(nodes: &[Node]) -> Vec<u8> {
        let mut out = Vec::new();
        for node in nodes {
            if let Node::Heading(h) = node {
                out.push(h.level);
            }
            out.extend(levels(node.children()));
        }
        out
    }

    #[test]
    fn sections_nest_under_the_enclosing_title() {
        // A fragment titled from 1, with a skipped level, inserted under a
        // level-2 title.
        let mut nodes = vec![
            paragraph((0, 1), vec![]),
            section(1, vec![section(3, vec![])]),
            section(1, vec![]),
        ];
        nest_sections(&mut nodes, 2);
        assert_eq!(levels(&nodes), [3, 5, 3]);

        // At the top level, a fragment starting at 2 starts at 1.
        let mut nodes = vec![section(2, vec![section(3, vec![])])];
        nest_sections(&mut nodes, 0);
        assert_eq!(levels(&nodes), [1, 2]);

        // Deep nesting stops at 6; plain headings keep their level.
        let mut nodes = vec![
            section(1, vec![section(2, vec![])]),
            Heading {
                span: None,
                level: 1,
                id: None,
                children: vec![],
            }
            .into(),
        ];
        nest_sections(&mut nodes, 5);
        assert_eq!(levels(&nodes), [6, 6, 1]);
    }

    #[test]
    fn spans_shift_or_pin_recursively() {
        let mut nodes = vec![paragraph((0, 5), vec![text("a "), emphasis((2, 5))])];
        shift_spans(&mut nodes, 10);
        assert_eq!(
            nodes,
            vec![paragraph((10, 15), vec![text("a "), emphasis((12, 15))])]
        );
        pin_spans(&mut nodes, Some(Span::new(1, 2)));
        assert_eq!(
            nodes,
            vec![paragraph((1, 2), vec![text("a "), emphasis((1, 2))])]
        );
    }

    /// The spans of `nodes` and what is in them, in order.
    fn spans(nodes: &[Node]) -> Vec<Option<Span>> {
        nodes
            .iter()
            .flat_map(|n| std::iter::once(n.span()).chain(spans(n.children())))
            .collect()
    }

    #[test]
    fn spans_in_other_files_do_not_shift() {
        let geo = Span::new(2, 5).in_source(0);
        let mut nodes = vec![paragraph((0, 5), vec![emphasis((2, 5))])];
        *nodes[0].children_mut().unwrap()[0].span_mut() = Some(geo);
        shift_spans(&mut nodes, 10);
        assert_eq!(spans(&nodes), [Some(Span::new(10, 15)), Some(geo), None]);

        // Nor does `finish` take them for places in the text.
        let mut d = warning(None, None);
        d.span = Some(geo);
        let mut p = params(None, Some(("/src/m.ts", 100)));
        if let Some(origin) = &mut p.origin {
            origin.spans = token_spans();
        }
        let done = finish(&p, result(vec![], vec![d.clone()]));
        assert_eq!(done.diagnostics, [d]);
    }

    #[test]
    fn spans_in_code_blocks_shift() {
        let mut nodes = vec![
            CodeBlock {
                span: Some(Span::new(0, 5)),
                value: "ab".into(),
                children: vec![emphasis((2, 4))],
                ..CodeBlock::default()
            }
            .into(),
        ];
        shift_spans(&mut nodes, 10);
        assert_eq!(
            spans(&nodes)[..2],
            [Some(Span::new(10, 15)), Some(Span::new(12, 14))]
        );
    }

    #[test]
    fn spans_go_to_the_origin() {
        let origin = |offset, spans| Origin {
            source: "/src/m.ts".into(),
            offset,
            spans,
        };
        let moved = |origin: &Origin| {
            let mut nodes = vec![paragraph((0, 8), vec![emphasis((3, 8)), text("c")])];
            spans_to_origin(&mut nodes, "abcTOKENxy", origin);
            nodes
        };
        let at = |start, end| Some(Span::new(start, end));
        let through = moved(&origin(0, token_spans()));
        assert_eq!(spans(&through), [at(10, 25), at(13, 25), None, None]);
        let by = moved(&origin(100, vec![]));
        assert_eq!(spans(&by), [at(100, 108), at(103, 108), None, None]);
        // One of no place in the file is dropped.
        let mut some = moved(&origin(0, pairs(&[((3, 8), (30, 35))])));
        assert_eq!(spans(&some), [None, at(30, 35), None, None]);

        // Then in a page.
        let mut page = Document::new("page.md");
        move_spans(&mut some, &Document::new("/src/m.ts"), &mut page);
        let there = Some(Span::new(30, 35).in_source(0));
        assert_eq!(spans(&some), [None, there, None, None]);
        assert_eq!(page.sources, ["/src/m.ts"]);
    }

    /// A caller would read them against its own document.
    #[test]
    fn fragments_have_no_spans_in_other_files() {
        let mut nodes = vec![paragraph((0, 5), vec![emphasis((2, 5))])];
        *nodes[0].span_mut() = Some(Span::new(0, 5).in_source(0));
        let block = Some(FragmentContext::Block);
        let done = finish(&params(block, None), result(nodes.clone(), vec![]));
        assert_eq!(
            spans(&done.document.children),
            [None, Some(Span::new(2, 5)), None]
        );
        // A whole document has its `sources`.
        let whole = result(nodes, vec![]);
        assert_eq!(finish(&params(None, None), whole.clone()), whole);
    }

    #[test]
    fn spans_move_between_documents() {
        let mut from = Document::new("b.md");
        from.sources = vec!["/src/geo.py".into(), "a.md".into(), "/src/no.py".into()];
        let with = |span| {
            let mut node = paragraph((0, 0), vec![]);
            *node.span_mut() = span;
            node
        };
        let at = |source| Some(Span::new(1, 2).in_source(source));
        let mut nodes = vec![
            with(Some(Span::new(1, 2))),
            Node::from(Paragraph {
                span: None,
                children: vec![with(at(0))],
            }),
            with(at(1)),
            with(at(9)),
        ];
        let mut into = Document::new("a.md");
        into.sources = vec!["/src/geo.py".into()];
        move_spans(&mut nodes, &from, &mut into);
        assert_eq!(
            spans(&nodes),
            [
                at(1),
                None,
                at(0),
                // The file moved into, and one `b.md` does not list.
                Some(Span::new(1, 2)),
                None,
            ]
        );
        // Only the files used.
        assert_eq!(into.sources, ["/src/geo.py", "b.md"]);
    }

    /// A paragraph's span may end after its line break, which is in no
    /// pair: it ends where its last line does.
    #[test]
    fn ends_between_pairs() {
        let text = "One.\n\nTwo.\ncopied\nEnd.";
        let spans = pairs(&[
            ((0, 4), (10, 14)),
            ((6, 10), (20, 24)),
            ((18, 22), (30, 34)),
        ]);
        let end = |at| map_offset(text, &spans, at, true);
        assert_eq!(end(5), Some(14));
        assert_eq!(end(11), Some(24));
        // Not after other text.
        assert_eq!(end(14), None);
        assert_eq!(end(18), Some(30));
        // A start is in a pair.
        assert_eq!(map_offset(text, &spans, 5, false), None);
        assert_eq!(map_offset(text, &spans, 11, false), None);
    }
}

//! Fragments: text parsed as a piece of a document (see "Fragments" in
//! `spec/wire.md`).
//!
//! A parser answering a request with a [`Fragment`] calls [`finish`] on
//! its result. A plugin that asks for one ([`Context::host_parse`]) and
//! inserts the nodes into its own document fixes their spans up with
//! [`shift_spans`] (the text is a contiguous slice of its source) or
//! [`pin_spans`] (it is not, e.g. it was de-indented), and renumbers its
//! section titles with [`nest_sections`].
//!
//! [`Context::host_parse`]: crate::Context::host_parse

use lsdocs_protocol::doctree::{Heading, Node, Span};
use lsdocs_protocol::{Fragment, FragmentContext, Origin, ParseParams, ParseResult};

/// Makes a parser's `result` for `params` what a fragment request asks
/// for. Without a fragment or origin, returns it unchanged.
///
/// - An inline fragment that parsed to one paragraph becomes that
///   paragraph's children. (Anything else is left as blocks.)
/// - With an `origin`, diagnostics about the text (whose `source` is the
///   request's `source`, or none) name `origin.source`, and their spans are
///   shifted by `origin.offset` (their fixes' edits too), or mapped through `origin.lines` (their fixes dropped). Node spans stay relative to the text.
pub fn finish(params: &ParseParams, mut result: ParseResult) -> ParseResult {
    if let Some(Fragment {
        context: FragmentContext::Inline,
    }) = params.fragment
        && let [Node::Paragraph(_)] = result.document.children.as_slice()
        && let Some(Node::Paragraph(paragraph)) = result.document.children.pop()
    {
        result.document.children = paragraph.children;
    }
    if let Some(origin) = &params.origin {
        apply_origin(&params.source, &params.text, origin, &mut result);
    }
    result
}

fn apply_origin(source: &str, text: &str, origin: &Origin, result: &mut ParseResult) {
    for d in &mut result.diagnostics {
        if d.source.as_deref().is_none_or(|s| s == source) {
            d.source = Some(origin.source.clone());
            if origin.lines.is_empty() {
                d.span = d.span.map(|s| shift(s, origin.offset));
                for edit in d.fixes.iter_mut().flat_map(|f| &mut f.edits) {
                    edit.span = shift(edit.span, origin.offset);
                }
            } else {
                // Edits would need the stripped markers back: dropped.
                d.fixes.clear();
                d.span = d.span.and_then(|s| {
                    let start = map_offset(text, &origin.lines, s.start)?;
                    let end = map_offset(text, &origin.lines, s.end)?;
                    Some(Span::new(start, end.max(start)))
                });
            }
        }
    }
}

/// Maps byte offset `at` of fragment `text` into its source through
/// `lines`, the source offset where each line of the text starts (see
/// [`Origin::lines`]). An offset past the last mapped line, with only
/// whitespace after that line, maps to the end of that line's text.
/// `None` if `at` is past the text, or on a line `lines` doesn't cover.
pub fn map_offset(text: &str, lines: &[u32], at: u32) -> Option<u32> {
    let at = usize::try_from(at).ok()?;
    if at > text.len() || lines.is_empty() {
        return None;
    }
    let mut start = 0;
    for (i, line) in text.split('\n').enumerate() {
        let end = start + line.len();
        if at <= end {
            if let Some(&base) = lines.get(i) {
                return base.checked_add(u32::try_from(at - start).ok()?);
            }
            break;
        }
        start = end + 1;
    }
    // Past the mapped lines: only trailing blank text may sit there.
    let last = lines.len() - 1;
    let (last_start, last_line) = text
        .split('\n')
        .scan(0, |pos, line| {
            let at = *pos;
            *pos += line.len() + 1;
            Some((at, line))
        })
        .nth(last)?;
    let rest = text.get(last_start + last_line.len()..)?;
    rest.trim().is_empty().then_some(())?;
    lines[last].checked_add(u32::try_from(last_line.len()).ok()?)
}

/// Adds `offset` to every span in `nodes`, recursively: for nodes parsed
/// from text found at `offset` in the source they are inserted into.
pub fn shift_spans(nodes: &mut [Node], offset: u32) {
    for node in nodes {
        let span = node.span_mut();
        *span = span.map(|s| shift(s, offset));
        if let Some(children) = node.children_mut() {
            shift_spans(children, offset);
        }
    }
}

/// Sets every span in `nodes` to `span`, recursively: for nodes parsed
/// from text that is not a slice of the source they are inserted into
/// (such as an included file), which all point at the place that brought
/// the text in. Nodes without a span keep none.
pub fn pin_spans(nodes: &mut [Node], span: Option<Span>) {
    for node in nodes {
        let own = node.span_mut();
        if own.is_some() {
            *own = span;
        }
        if let Some(children) = node.children_mut() {
            pin_spans(children, span);
        }
    }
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

fn shift(span: Span, offset: u32) -> Span {
    Span::new(
        span.start.saturating_add(offset),
        span.end.saturating_add(offset),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use lsdocs_protocol::doctree::{Document, Emphasis, Paragraph, text};
    use lsdocs_protocol::{Diagnostic, Severity};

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
            fragment: fragment.map(|context| Fragment { context }),
            origin: origin.map(|(source, offset)| Origin {
                source: source.into(),
                offset,
                ..Origin::default()
            }),
            ..ParseParams::default()
        }
    }

    #[test]
    fn line_map_moves_spans() {
        let mut d = warning(Some("page.md"), Some((4, 5)));
        d.fixes = vec![lsdocs_protocol::Fix::default()];
        let mut p = params(None, Some(("/src/m.py", 0)));
        p.text = "ab\ncd\n".into();
        if let Some(origin) = &mut p.origin {
            origin.lines = vec![100, 200];
        }
        let done = finish(&p, result(vec![], vec![d]));
        assert_eq!(done.diagnostics[0].span, Some(Span::new(201, 202)));
        assert_eq!(done.diagnostics[0].source.as_deref(), Some("/src/m.py"));
        assert!(done.diagnostics[0].fixes.is_empty());
    }

    #[test]
    fn span_crossing_lines_maps_both_ends() {
        let lines = [100, 200];
        assert_eq!(map_offset("ab\ncd\n", &lines, 1), Some(101));
        assert_eq!(map_offset("ab\ncd\n", &lines, 4), Some(201));
    }

    #[test]
    fn span_at_text_end_maps() {
        assert_eq!(map_offset("ab", &[7], 2), Some(9));
        assert_eq!(map_offset("ab\n", &[7], 3), Some(9));
        assert_eq!(map_offset("ab", &[7], 3), None);
        assert_eq!(map_offset("ab\ncd", &[7], 4), None, "line 1 has no entry");
    }

    #[test]
    fn crlf_source_lines_map() {
        // The source is "ab\r\ncd"; the extractor dropped the `\r`.
        assert_eq!(map_offset("ab\ncd", &[0, 4], 3), Some(4));
        assert_eq!(map_offset("ab\ncd", &[0, 4], 5), Some(6));
    }

    #[test]
    fn multibyte_lines_map() {
        assert_eq!(map_offset("\u{e9}x\ny", &[10, 20], 2), Some(12));
        assert_eq!(map_offset("\u{e9}x\ny", &[10, 20], 3), Some(13));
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
}

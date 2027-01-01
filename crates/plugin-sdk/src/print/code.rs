//! Code for print: lines of pieces, each with one look.

use std::ops::{Range, RangeInclusive};

use lsdocs_protocol::doctree::{CodeBlock, Link, Node};
use serde_json::Value;

use super::colors::{Style, scope_style};

/// A piece of code with one look. It has no line break.
#[derive(Debug, Clone, PartialEq)]
pub struct Run<'a> {
    /// The code.
    pub text: String,
    /// Its look.
    pub style: Style,
    /// The link it is in.
    pub link: Option<&'a Link>,
    /// Whether it is (part of) the name a signature is of.
    pub name: bool,
}

/// A block of code.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Code<'a> {
    /// Its lines. Empty for a block without code.
    pub lines: Vec<Vec<Run<'a>>>,
    /// Its title (`title=` in its info string).
    pub title: Option<String>,
    /// The number of its first line, if its lines are numbered.
    pub first_number: Option<u32>,
    /// The lines to emphasize, the block's first line being 1.
    pub emphasized: Vec<RangeInclusive<u32>>,
}

impl<'a> Code<'a> {
    /// The code of a `code_block`, or of a `custom:highlight` around one,
    /// with its colors; `None` for another node. `names` are byte ranges of
    /// the block's code, as an `api-signature` has them.
    pub fn of(node: &'a Node, names: &[Range<usize>]) -> Option<Self> {
        let (block, tokens) = match node {
            Node::CodeBlock(block) => (Some(block), None),
            Node::Custom(n) if n.kind == "highlight" => (
                n.children.iter().find_map(|child| match child {
                    Node::CodeBlock(block) => Some(block),
                    _ => None,
                }),
                n.attrs.get("tokens"),
            ),
            _ => return None,
        };
        let highlighted = tokens.and_then(|tokens| {
            let mut pieces = Pieces::default();
            pieces.tokens(tokens, Style::default())?;
            Some(pieces)
        });
        let mut pieces = match (highlighted, block) {
            (Some(pieces), _) => pieces,
            (None, Some(block)) => Pieces::plain(&block.value),
            (None, None) => return None,
        };
        let mut links = Vec::new();
        let mut names = names;
        if let Some(block) = block {
            if !block.children.is_empty() {
                let mut text = String::new();
                find_links(&block.children, &mut text, &mut links);
                // A reference that got other text when it was resolved: the
                // colors are for the old one.
                if !same(&text, &pieces.text) {
                    pieces = Pieces::plain(&text);
                }
            }
            if !same(&block.value, &pieces.text) {
                names = &[];
            }
        }
        let mut code = Self {
            lines: pieces.lines(&links, names),
            ..Self::default()
        };
        if let Some(block) = block {
            code.read_info(block);
        }
        Some(code)
    }

    /// Reads Sphinx's options (`linenos`, `lineno-start=`,
    /// `emphasize-lines=`, `title=`) and MkDocs' (`linenums=`, `hl_lines=`)
    /// from the block's info string.
    fn read_info(&mut self, block: &CodeBlock) {
        let mut numbered = false;
        let mut start = 1;
        for (key, value) in info_options(block.info.as_deref().unwrap_or_default()) {
            match (key.as_str(), value) {
                ("linenos", None) => numbered = true,
                ("lineno-start", Some(n)) => start = n.parse().unwrap_or(start),
                ("linenums", Some(n)) => {
                    numbered = true;
                    start = n.parse().unwrap_or(start);
                }
                ("emphasize-lines" | "hl_lines", Some(spec)) => {
                    self.emphasized = line_ranges(&spec);
                }
                ("title", Some(text)) if !text.is_empty() => self.title = Some(text),
                _ => {}
            }
        }
        self.first_number = numbered.then_some(start);
    }
}

/// Whether two texts are the same but for line breaks at their ends.
fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('\n') == b.trim_end_matches('\n')
}

/// A text, and the looks of its pieces.
#[derive(Default)]
struct Pieces {
    text: String,
    styles: Vec<(Range<usize>, Style)>,
}

impl Pieces {
    fn plain(text: &str) -> Self {
        let mut pieces = Self::default();
        pieces.push(text, Style::default());
        pieces
    }

    fn push(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.push_str(text);
        match self.styles.last_mut() {
            Some((range, last)) if *last == style => range.end = self.text.len(),
            _ => self.styles.push((start..self.text.len(), style)),
        }
    }

    /// Adds a list of tokens: texts, and `[scope, tokens]`. `None` if it is
    /// something else.
    fn tokens(&mut self, tokens: &Value, around: Style) -> Option<()> {
        for token in tokens.as_array()? {
            if let Some(text) = token.as_str() {
                self.push(text, around);
                continue;
            }
            let [scope, inner] = token.as_array()?.as_slice() else {
                return None;
            };
            let own = scope_style(scope.as_str()?).unwrap_or_default();
            self.tokens(
                inner,
                Style {
                    color: own.color.or(around.color),
                    bold: own.bold || around.bold,
                    italic: own.italic || around.italic,
                },
            )?;
        }
        Some(())
    }

    /// The lines, cut where a look, a link or a name begins or ends.
    fn lines<'a>(
        &self,
        links: &[(Range<usize>, &'a Link)],
        names: &[Range<usize>],
    ) -> Vec<Vec<Run<'a>>> {
        let text = self.text.strip_suffix('\n').unwrap_or(&self.text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        if text.is_empty() {
            return Vec::new();
        }
        let mut cuts: Vec<usize> = self
            .styles
            .iter()
            .map(|(range, _)| range)
            .chain(links.iter().map(|(range, _)| range))
            .chain(names)
            .flat_map(|range| [range.start, range.end])
            .filter(|at| text.is_char_boundary(*at))
            .chain([0, text.len()])
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        // Both are in order, and none is in another.
        let mut styles = self.styles.iter().peekable();
        let mut links = links.iter().peekable();
        let mut lines = vec![Vec::new()];
        for pair in cuts.windows(2) {
            let &[start, end] = pair else { continue };
            let Some(piece) = text.get(start..end) else {
                continue;
            };
            while styles.next_if(|(range, _)| range.end <= start).is_some() {}
            while links.next_if(|(range, _)| range.end <= start).is_some() {}
            let run = Run {
                text: String::new(),
                style: styles
                    .peek()
                    .filter(|(range, _)| range.contains(&start))
                    .map(|(_, style)| *style)
                    .unwrap_or_default(),
                link: links
                    .peek()
                    .filter(|(range, _)| range.contains(&start))
                    .map(|(_, link)| *link),
                name: names.iter().any(|range| range.contains(&start)),
            };
            for (i, part) in piece.split('\n').enumerate() {
                if i > 0 {
                    lines.push(Vec::new());
                }
                let part = part.strip_suffix('\r').unwrap_or(part);
                if let Some(line) = lines.last_mut().filter(|_| !part.is_empty()) {
                    line.push(Run {
                        text: part.to_owned(),
                        ..run.clone()
                    });
                }
            }
        }
        lines
    }
}

/// Adds the text of `nodes` to `text`, and the links in them to `links`. A
/// link in a link counts as the outer one.
fn find_links<'a>(nodes: &'a [Node], text: &mut String, links: &mut Vec<(Range<usize>, &'a Link)>) {
    for node in nodes {
        match node {
            Node::Text(n) => text.push_str(&n.value),
            Node::InlineCode(n) => text.push_str(&n.value),
            Node::Image(n) => text.push_str(&n.alt),
            Node::Link(n) => {
                let start = text.len();
                find_links(&n.children, text, &mut Vec::new());
                links.push((start..text.len(), n));
            }
            other => find_links(other.children(), text, links),
        }
    }
}

/// A block's info string as options: words separated by white space, each
/// `key` or `key=value`, where the value may be quoted.
fn info_options(info: &str) -> Vec<(String, Option<String>)> {
    let mut options = Vec::new();
    let mut chars = info.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut key = String::new();
        while let Some(c) = chars.next_if(|c| !c.is_whitespace() && *c != '=') {
            key.push(c);
        }
        let mut value = None;
        if chars.next_if_eq(&'=').is_some() {
            let quote = chars.next_if(|c| matches!(c, '"' | '\''));
            let end = |c: &char| match quote {
                Some(quote) => *c == quote,
                None => c.is_whitespace(),
            };
            let mut text = String::new();
            while let Some(c) = chars.next_if(|c| !end(c)) {
                text.push(c);
            }
            if quote.is_some() {
                chars.next();
            }
            value = Some(text);
        }
        if key.is_empty() && value.is_none() {
            return options;
        }
        options.push((key, value));
    }
}

/// The lines that `1,3-4` or `1 3-4` names.
fn line_ranges(spec: &str) -> Vec<RangeInclusive<u32>> {
    spec.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|part| match part.split_once('-') {
            // `-3`: from the start; `3-`: to the end.
            Some(("", last)) => Some(1..=last.parse().ok()?),
            Some((first, "")) => Some(first.parse().ok()?..=u32::MAX),
            Some((first, last)) => Some(first.parse().ok()?..=last.parse().ok()?),
            None => part.parse().ok().map(|n| n..=n),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::single_range_in_vec_init)]
    use lsdocs_protocol::doctree::{Custom, Text};
    use serde_json::json;

    use super::super::colors::Rgb;
    use super::*;

    fn block(value: &str) -> CodeBlock {
        CodeBlock {
            value: value.into(),
            ..CodeBlock::default()
        }
    }

    fn highlight(block: CodeBlock, tokens: Value) -> Node {
        Node::Custom(Custom {
            kind: "highlight".into(),
            attrs: [("tokens".to_owned(), tokens)].into(),
            children: vec![block.into()],
            ..Custom::default()
        })
    }

    fn text(value: &str) -> Node {
        Text {
            value: value.into(),
            ..Text::default()
        }
        .into()
    }

    fn link(value: &str) -> Node {
        Link {
            url: "u".into(),
            children: vec![text(value)],
            ..Link::default()
        }
        .into()
    }

    /// Each line's runs as text, with what they are: `#` a color, `@` a
    /// link, `!` the name.
    fn shown(code: &Code<'_>) -> Vec<Vec<String>> {
        let run = |run: &Run<'_>| {
            let mut out = run.text.clone();
            for (is, mark) in [
                (run.style.color.is_some(), '#'),
                (run.link.is_some(), '@'),
                (run.name, '!'),
            ] {
                if is {
                    out.push(mark);
                }
            }
            out
        };
        let line = |line: &Vec<Run<'_>>| line.iter().map(run).collect();
        code.lines.iter().map(line).collect()
    }

    #[test]
    fn tokens_become_runs() {
        let node = highlight(
            block("// a\n bx"),
            json!([["comment.line", [["punctuation", ["//"]], " a\n b"]], "x"]),
        );
        let code = Code::of(&node, &[]).unwrap();
        assert_eq!(shown(&code), [vec!["// a#"], vec![" b#", "x"]]);
        let style = code.lines[0][0].style;
        assert_eq!(style.color, Some(Rgb(0x6e, 0x77, 0x81)));
        assert!(style.italic);
    }

    #[test]
    fn links_cut_runs() {
        let block = CodeBlock {
            children: vec![text("std::"), link("Vec"), text(" x")],
            ..block("std::Vec x\n")
        };
        let node = highlight(block, json!([["support", ["std::Vec"]], " x\n"]));
        let code = Code::of(&node, &[]).unwrap();
        assert_eq!(shown(&code), [["std::#", "Vec#@", " x"]]);
    }

    #[test]
    fn other_text_wins() {
        let block = CodeBlock {
            children: vec![text("a "), link("Other")],
            ..block("a B")
        };
        let node = highlight(block, json!([["keyword", ["a"]], " B"]));
        let code = Code::of(&node, &[2..3]).unwrap();
        assert_eq!(shown(&code), [["a ", "Other@"]]);
    }

    #[test]
    fn names_are_marked() {
        let node = Node::CodeBlock(block("fn f()\nfn g()"));
        let code = Code::of(&node, &[3..4, 10..11]).unwrap();
        assert_eq!(shown(&code), [["fn ", "f!", "()"], ["fn ", "g!", "()"]]);
        // A range that is not in the code is no reason to fail.
        let code = Code::of(&node, &[90..95]).unwrap();
        assert_eq!(shown(&code), [["fn f()"], ["fn g()"]]);
    }

    #[test]
    fn a_long_listing_takes_no_time() {
        let line = json!([["keyword", ["let"]], " x = ", ["string", ["y"]], ";\n"]);
        let line = line.as_array().unwrap();
        let tokens: Vec<Value> = (0..50_000).flat_map(|_| line.clone()).collect();
        let node = highlight(block(&"let x = y;\n".repeat(50_000)), tokens.into());
        let start = std::time::Instant::now();
        assert_eq!(Code::of(&node, &[]).unwrap().lines.len(), 50_000);
        // Minutes, if each piece looks through all of them.
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn a_last_line_break_is_no_line() {
        let lines = |value: &str| {
            let node = Node::CodeBlock(block(value));
            Code::of(&node, &[]).unwrap().lines.len()
        };
        assert_eq!(lines("a\n"), 1);
        assert_eq!(lines("a\r\n\r\nb"), 3);
        assert_eq!(lines(""), 0);
        assert_eq!(lines("\n"), 0);
        assert_eq!(lines("\r\n"), 0);
        // As the website numbers them.
        assert_eq!(lines("a\n\n\n"), 3);
        assert_eq!(lines("a\r\n\r\n"), 2);
        let node = Node::CodeBlock(block("a\r\nb\r\n"));
        assert_eq!(shown(&Code::of(&node, &[]).unwrap()), [["a"], ["b"]]);
    }

    #[test]
    fn what_is_no_code() {
        assert_eq!(Code::of(&text("x"), &[]), None);
        // Tokens that are none: the code is plain.
        let node = highlight(block("x"), json!([["a", "x"]]));
        assert_eq!(shown(&Code::of(&node, &[]).unwrap()), [["x"]]);
    }

    #[test]
    fn options_in_the_info() {
        for info in [
            "linenos lineno-start=5 emphasize-lines=1,3-4 title=\"a b\"",
            "linenums=\"5\" hl_lines=\"1 3-4\" title='a b'",
        ] {
            let node = Node::CodeBlock(CodeBlock {
                info: Some(info.into()),
                ..block("x")
            });
            let code = Code::of(&node, &[]).unwrap();
            assert_eq!(code.first_number, Some(5), "{info}");
            assert_eq!(code.emphasized, [1..=1, 3..=4], "{info}");
            assert_eq!(code.title.as_deref(), Some("a b"), "{info}");
        }
        let node = Node::CodeBlock(CodeBlock {
            info: Some("lineno-start=5 whatever".into()),
            ..block("x")
        });
        assert_eq!(Code::of(&node, &[]).unwrap().first_number, None);
        assert_eq!(line_ranges("-3,5-"), [1..=3, 5..=u32::MAX]);
    }
}

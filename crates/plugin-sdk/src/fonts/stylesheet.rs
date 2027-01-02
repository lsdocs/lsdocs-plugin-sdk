//! The stylesheet of a font: its `@font-face` rules and the files they name.

use std::ops::Range;

/// What a stylesheet has, read from its `@font-face` rules.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stylesheet {
    /// The name that its rules give the font.
    pub family: String,
    /// The file to load early: of the upright, regular font with basic Latin
    /// letters, if it is a `woff2`.
    pub preload: Option<String>,
    /// Its `@font-face` rules, in order.
    pub faces: Vec<Face>,
    /// Each `url(...)`, in order.
    urls: Vec<Url>,
}

/// A `url(...)` of a stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Url {
    /// Where it is, with `url(` and `)`.
    at: Range<usize>,
    /// What it names.
    text: String,
}

/// What a `url(...)` names.
enum Target<'a> {
    /// A file, relative to the stylesheet, and what follows its name
    /// (`?#iefix`, `#name`).
    File(&'a str, &'a str),
    /// A URL that is none of the project's files.
    Elsewhere,
    /// The data itself.
    Data,
    /// A part of a document.
    Nothing,
}

impl Url {
    fn target(&self) -> Target<'_> {
        let text = self.text.as_str();
        let scheme = text.split_once(':').is_some_and(|(scheme, _)| {
            scheme.len() > 1
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        });
        let start = text.get(..5);
        if start.is_some_and(|start| start.eq_ignore_ascii_case("data:")) {
            Target::Data
        } else if text.is_empty() || text.starts_with('#') {
            Target::Nothing
        } else if scheme || text.starts_with('/') {
            Target::Elsewhere
        } else {
            let end = text.find(['?', '#']).unwrap_or(text.len());
            Target::File(&text[..end], &text[end..])
        }
    }
}

/// A `@font-face` rule, as far as it is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// The files of its `src`, relative to the stylesheet and as they are
    /// written there ([`decoded`](super::decoded) makes paths of them).
    pub files: Vec<String>,
    /// The URLs of its `src` that are none of the project's files.
    pub elsewhere: Vec<String>,
    /// Whether its `src` has a font in the stylesheet itself (`data:`).
    pub embedded: bool,
    /// Whether it is italic or oblique.
    pub italic: bool,
    /// The lowest and the highest weight, which are one for a font that is
    /// not variable.
    pub weight: (f32, f32),
    /// The characters that it is for, the first and the last of each range.
    /// None are all characters.
    pub ranges: Vec<(u32, u32)>,
    family: Option<String>,
}

impl Default for Face {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            elsewhere: Vec::new(),
            embedded: false,
            italic: false,
            weight: (400.0, 400.0),
            ranges: Vec::new(),
            family: None,
        }
    }
}

impl Stylesheet {
    /// Reads the file `name`. Returns its text, without a mark of its
    /// encoding, and what it has. Errors name it.
    pub fn from_file(name: &str, bytes: Vec<u8>) -> Result<(String, Self), String> {
        let css =
            String::from_utf8(bytes).map_err(|_| format!("the stylesheet {name} is not UTF-8"))?;
        let css = css.trim_start_matches('\u{feff}').to_owned();
        let sheet = Self::read(&css).map_err(|e| format!("the stylesheet {name} {e}"))?;
        Ok((css, sheet))
    }

    /// Reads a stylesheet. Errors go after its path.
    pub fn read(css: &str) -> Result<Self, String> {
        let (mut faces, mut urls) = (Vec::<Face>::new(), Vec::new());
        // The rules that are open: whether each is a `@font-face`.
        let mut open = Vec::new();
        // What was read since the last rule or declaration, without comments
        // and the contents of `url(...)`, and where its URLs are in `urls`.
        let (mut text, mut from) = (String::new(), 0);
        // The end of the text closes what is open.
        for token in tokens(css).into_iter().chain([Token::Other('}')]) {
            match token {
                Token::Comment => text.push(' '),
                Token::String(string) => text.push_str(string),
                Token::Url(url) => {
                    text.push_str("url()");
                    urls.push(url);
                }
                Token::Other('{') => {
                    let is_face = text.trim().eq_ignore_ascii_case("@font-face");
                    if is_face {
                        faces.push(Face::default());
                    }
                    open.push(is_face);
                    text.clear();
                    from = urls.len();
                }
                Token::Other(end @ (';' | '}')) => {
                    if text.trim().to_ascii_lowercase().starts_with("@import") {
                        return Err("has an `@import`, which is not read: write the \
                                    `@font-face` rules into the stylesheet itself"
                            .into());
                    }
                    if open.last() == Some(&true)
                        && let Some(face) = faces.last_mut()
                    {
                        face.declare(&text, &urls[from..]);
                    }
                    if end == '}' {
                        open.pop();
                    }
                    text.clear();
                    from = urls.len();
                }
                Token::Other(c) => text.push(c),
            }
        }

        if faces.is_empty() {
            return Err("has no `@font-face` rule".into());
        }
        let mut families: Vec<&str> = Vec::new();
        for family in faces.iter().filter_map(|face| face.family.as_deref()) {
            let same = |other: &&str| other.to_lowercase() == family.to_lowercase();
            if !families.iter().any(same) {
                families.push(family);
            }
        }
        let family = match families[..] {
            [] => return Err("has no `font-family` in its `@font-face` rules".into()),
            [family] => family.to_owned(),
            _ => {
                return Err(format!(
                    "has rules for more than one font ({}): write a stylesheet for each",
                    families.join(", ")
                ));
            }
        };
        // Of the rules that have a letter, browsers take the last.
        let preload = faces
            .iter()
            .rev()
            .find(|face| {
                let (low, high) = face.weight;
                !face.italic && low <= 400.0 && 400.0 <= high && face.has('A')
            })
            .and_then(|face| {
                let is_woff2 = |file: &&String| file.to_ascii_lowercase().ends_with(".woff2");
                face.files.iter().find(is_woff2).cloned()
            });
        Ok(Self {
            family,
            preload,
            faces,
            urls,
        })
    }

    /// The files it names, relative to it, each once.
    pub fn files(&self) -> Vec<&str> {
        let mut files = Vec::new();
        for url in &self.urls {
            if let Target::File(file, _) = url.target()
                && !files.contains(&file)
            {
                files.push(file);
            }
        }
        files
    }

    /// Its URLs that are none of the project's files.
    pub fn elsewhere(&self) -> Vec<&str> {
        self.urls
            .iter()
            .filter(|url| matches!(url.target(), Target::Elsewhere))
            .map(|url| url.text.as_str())
            .collect()
    }

    /// The stylesheet `css`, which this was read from, with other names for
    /// its files. They need no escapes.
    pub fn with_files(&self, css: &str, name: impl Fn(&str) -> String) -> String {
        let (mut out, mut from) = (String::with_capacity(css.len()), 0);
        for url in &self.urls {
            if let Target::File(file, suffix) = url.target() {
                // A query is for caches, which the names take care of. Old
                // browsers need that of `eot` files.
                let suffix = if file.to_ascii_lowercase().ends_with(".eot") {
                    suffix
                } else {
                    suffix.find('#').map_or("", |at| &suffix[at..])
                };
                out.push_str(&css[from..url.at.start]);
                out.push_str(&format!(
                    "url(\"{}{suffix}\")",
                    name(file),
                    suffix = in_css(suffix)
                ));
                from = url.at.end;
            }
        }
        out.push_str(&css[from..]);
        out
    }
}

impl Face {
    /// Whether the rule is for this character. The file may lack it all the
    /// same.
    pub fn has(&self, c: char) -> bool {
        let c = u32::from(c);
        let has = |(first, last): &(u32, u32)| *first <= c && c <= *last;
        self.ranges.is_empty() || self.ranges.iter().any(has)
    }

    /// Reads a declaration, `name: value`, whose URLs are `urls`.
    fn declare(&mut self, text: &str, urls: &[Url]) {
        let Some((name, value)) = text.split_once(':') else {
            return;
        };
        let value = value.trim();
        let lower = value.to_ascii_lowercase();
        match name.trim().to_ascii_lowercase().as_str() {
            "font-family" => {
                self.family = Some(if value.starts_with(['"', '\'']) {
                    unquoted(value)
                } else {
                    let words: Vec<&str> = value.split_whitespace().collect();
                    unquoted(&words.join(" "))
                });
            }
            "font-style" => self.italic = lower != "normal",
            "font-weight" => {
                let weight = |word: &str| match word {
                    "normal" => Some(400.0),
                    "bold" => Some(700.0),
                    _ => word.parse().ok().filter(|w| (1.0..=1000.0).contains(w)),
                };
                let weights: Option<Vec<f32>> = lower.split_whitespace().map(weight).collect();
                match weights.as_deref() {
                    Some([one]) => self.weight = (*one, *one),
                    Some([one, other]) => self.weight = (one.min(*other), one.max(*other)),
                    _ => {}
                }
            }
            "unicode-range" => {
                let ranges = lower.split(',').map(|range| range_of(range.trim()));
                if let Some(ranges) = ranges.collect() {
                    self.ranges = ranges;
                }
            }
            "src" => {
                (self.files, self.elsewhere, self.embedded) = Default::default();
                for url in urls {
                    match url.target() {
                        Target::File(file, _) => self.files.push(file.to_owned()),
                        Target::Elsewhere => self.elsewhere.push(url.text.clone()),
                        Target::Data => self.embedded = true,
                        Target::Nothing => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// A range of `unicode-range`, in lower case: `u+41`, `u+0-ff` or `u+4?`.
/// None if it is no range for a browser.
fn range_of(range: &str) -> Option<(u32, u32)> {
    let range = range.strip_prefix("u+")?;
    let (first, last) = match range.split_once('-') {
        Some((first, last)) => (first.to_owned(), last.to_owned()),
        None => {
            let digits = range.trim_end_matches('?').len();
            let any = range.len() - digits;
            let with = |digit: &str| range[..digits].to_owned() + &digit.repeat(any);
            (with("0"), with("f"))
        }
    };
    let number = |text: &str| {
        let is_hex = text.len() <= 6 && text.bytes().all(|b| b.is_ascii_hexdigit());
        u32::from_str_radix(text, 16).ok().filter(|_| is_hex)
    };
    let (first, last) = (number(&first)?, number(&last)?);
    (first <= last && last <= u32::from(char::MAX)).then_some((first, last))
}

/// `name` for a text between double quotes in CSS, in a stylesheet, a
/// `<style>` or a `style` attribute: nothing is left that HTML would escape.
pub fn in_css(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            c if c.is_control() || "\"'\\<>&/".contains(c) => {
                out.push_str(&format!("\\{:x} ", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// A piece of a stylesheet.
enum Token<'a> {
    Comment,
    /// A string, with its quotes.
    String(&'a str),
    Url(Url),
    Other(char),
}

/// The pieces of a stylesheet, in order.
fn tokens(css: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(c) = css[at..].chars().next() {
        let rest = &css[at..];
        let length = if let Some(comment) = rest.strip_prefix("/*") {
            tokens.push(Token::Comment);
            comment.find("*/").map_or(rest.len(), |end| end + 4)
        } else if matches!(c, '"' | '\'') {
            let length = string_length(rest, c);
            tokens.push(Token::String(&rest[..length]));
            length
        } else if rest
            .get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("url("))
            && !css[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_'))
        {
            let inner = &rest[4..];
            let blank = inner.len() - inner.trim_start().len();
            let inner = &inner[blank..];
            let end = match inner.chars().next() {
                Some(quote @ ('"' | '\'')) => string_length(inner, quote),
                _ => 0,
            };
            let end = end + inner[end..].find(')').unwrap_or(inner.len() - end);
            let length = (4 + blank + end + 1).min(rest.len());
            tokens.push(Token::Url(Url {
                at: at..at + length,
                text: unquoted(inner[..end].trim()),
            }));
            length
        } else {
            tokens.push(Token::Other(c));
            c.len_utf8()
        };
        at += length;
    }
    tokens
}

/// How long the string is that `text` starts with, with its quotes.
fn string_length(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if c == quote => return at + c.len_utf8(),
            _ => {}
        }
    }
    text.len()
}

/// What a string, or a text without quotes, says: escapes are resolved.
fn unquoted(text: &str) -> String {
    let inner = ['"', '\'']
        .iter()
        .find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(text);
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = String::new();
        while code.len() < 6
            && let Some(digit) = chars.next_if(char::is_ascii_hexdigit)
        {
            code.push(digit);
        }
        if code.is_empty() {
            // An escaped line break is nothing.
            out.extend(chars.next().filter(|c| *c != '\n'));
        } else {
            chars.next_if(|c| c.is_whitespace());
            let c = u32::from_str_radix(&code, 16).ok().and_then(char::from_u32);
            out.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// As Fontsource's packages are: a rule for each subset and style.
    #[test]
    fn fontsource_package() {
        let face = |subset: &str, style: &str, range: &str| {
            format!(
                "@font-face {{\n  font-family: 'Roboto Variable';\n  font-style: {style};\n  \
                 font-display: swap;\n  font-weight: 100 900;\n  src: \
                 url(./files/roboto-{subset}-wght-{style}.woff2) format('woff2-variations');\n  \
                 unicode-range: {range};\n}}\n"
            )
        };
        let css = [
            face("greek", "normal", "U+0370-0377,U+037A-037F"),
            face("latin", "italic", "U+0000-00FF,U+0131"),
            face("latin", "normal", "U+0000-00FF,U+0131"),
        ]
        .concat();

        let sheet = Stylesheet::read(&css).unwrap();

        assert_eq!(sheet.family, "Roboto Variable");
        assert_eq!(
            sheet.files(),
            [
                "./files/roboto-greek-wght-normal.woff2",
                "./files/roboto-latin-wght-italic.woff2",
                "./files/roboto-latin-wght-normal.woff2"
            ]
        );
        assert_eq!(
            sheet.preload.as_deref(),
            Some("./files/roboto-latin-wght-normal.woff2")
        );
        assert!(sheet.elsewhere().is_empty());
        let same = sheet.with_files(&css, str::to_owned);
        assert_eq!(same.replace('"', ""), css);
    }

    /// The forms in stylesheets that font shops and generators make.
    #[test]
    fn a_kit() {
        let css = r#"/* url(old.woff2) @font-face { font-family: Old } */
@FONT-FACE{font-family:"My \"Font\" \41";src:url('../My%20Font.eot');
  src:local("x; url(no.woff)"), URL( "../My%20Font.eot?#iefix" ) format("embedded-opentype"),
    url(font.woff2)format("woff2"),url(data:font/woff;base64,AA==) /* ) */, url('font.svg#f');
  font-weight:normal}
@font-face { font-family: 'My "Font" A'; font-weight: bold; src: url(https://x.org/b.woff2), url(//x.org/b.ttf) , url(/b.otf) }
.icon::before { content: "url(no.png) }"; background: url(back.png); my-url(no) }
"#;
        let sheet = Stylesheet::read(css).unwrap();

        assert_eq!(sheet.family, "My \"Font\" A");
        assert_eq!(
            sheet.files(),
            ["../My%20Font.eot", "font.woff2", "font.svg", "back.png"]
        );
        assert_eq!(sheet.preload.as_deref(), Some("font.woff2"));
        assert_eq!(
            sheet.elsewhere(),
            ["https://x.org/b.woff2", "//x.org/b.ttf", "/b.otf"]
        );
        let new = sheet.with_files(css, |file| format!("N{}", file.len()));
        for part in [
            "/* url(old.woff2) @font-face",
            r#"src:url("N16");"#,
            r#"url("N16?#iefix") format("embedded-opentype")"#,
            r#"url("N10")format("woff2"),url(data:font/woff;base64,AA==) /* ) */, url("N8#f");"#,
            r#"url(https://x.org/b.woff2), url(//x.org/b.ttf)"#,
            r#"content: "url(no.png) }"; background: url("N8"); my-url(no) }"#,
        ] {
            assert!(new.contains(part), "no {part} in {new}");
        }
    }

    #[test]
    fn preloads_the_regular_font() {
        let face = |declarations: &str, file: &str| {
            format!("@font-face {{ font-family: A; {declarations}; src: url({file}) }}")
        };
        for (css, expected) in [
            (
                face("font-weight: 700", "bold.woff2") + &face("font-weight: 400", "regular.woff2"),
                Some("regular.woff2"),
            ),
            (face("unicode-range: U+4?", "a.woff2"), Some("a.woff2")),
            (
                face("unicode-range: U+20-7E", "math.woff2")
                    + &face("unicode-range: U+0-FF", "latin.woff2")
                    + &face("unicode-range: U+2000", "extra.woff2"),
                Some("latin.woff2"),
            ),
            (face("unicode-range: U+5?, U+61", "a.woff2"), None),
            (face("font-style: oblique 5deg", "a.woff2"), None),
            (face("font-style: normal", "a.woff"), None),
        ] {
            let sheet = Stylesheet::read(&css).unwrap();
            assert_eq!(sheet.preload.as_deref(), expected, "{css}");
        }
    }

    #[test]
    fn faces_of_a_stylesheet() {
        let css = "@font-face{font-family:A;src:url(old.eot);\
                   src:local(A),url(a.woff2)format('woff2'),url('b%20c.ttf'),url(https://x.org/d.otf),\
                   url(data:font/woff;base64,AA==);unicode-range:U+41, u+4??,\n U+100-17F}\
                   @font-face{font-family:A;font-weight:bold;font-style:oblique 5deg;src:url(e.ttf)}\
                   @font-face{font-family:A;font-weight:100 900;unicode-range:U+41,x;src:url(f.ttf)}";
        let faces = Stylesheet::read(css).unwrap().faces;
        let family = Some("A".to_owned());
        assert_eq!(
            faces,
            [
                Face {
                    files: vec!["a.woff2".into(), "b%20c.ttf".into()],
                    elsewhere: vec!["https://x.org/d.otf".into()],
                    embedded: true,
                    italic: false,
                    weight: (400.0, 400.0),
                    ranges: vec![(0x41, 0x41), (0x400, 0x4ff), (0x100, 0x17f)],
                    family: family.clone(),
                },
                Face {
                    files: vec!["e.ttf".into()],
                    italic: true,
                    weight: (700.0, 700.0),
                    family: family.clone(),
                    ..Face::default()
                },
                Face {
                    files: vec!["f.ttf".into()],
                    weight: (100.0, 900.0),
                    family,
                    ..Face::default()
                },
            ]
        );
        assert!(faces[0].has('A') && faces[0].has('\u{4ff}') && !faces[0].has('B'));
        assert!(faces[1].has('B'));
    }

    /// As in browsers, a declaration with a mistake is none.
    #[test]
    fn mistakes_in_a_face() {
        let face = |declarations: &str| {
            let css = format!("@font-face{{font-family:A;{declarations}}}");
            Stylesheet::read(&css).unwrap().faces.remove(0)
        };
        for range in [
            "U+FF-41",
            "U+41-FFFFFFF",
            "U+110000",
            "U++41",
            "U+",
            "U+4?-5?",
            "U+41,",
            "x",
        ] {
            let css = format!("unicode-range:U+61;unicode-range:{range}");
            assert_eq!(face(&css).ranges, [(0x61, 0x61)], "{range}");
        }
        assert_eq!(
            face("unicode-range:U+10????").ranges,
            [(0x10_0000, 0x10_ffff)]
        );
        for (weight, expected) in [
            ("900 100", (100.0, 900.0)),
            ("nan", (700.0, 700.0)),
            ("0", (700.0, 700.0)),
            ("1 1001", (700.0, 700.0)),
            ("bold bolder", (700.0, 700.0)),
            ("normal", (400.0, 400.0)),
        ] {
            let css = format!("font-weight:700;font-weight:{weight}");
            assert_eq!(face(&css).weight, expected, "{weight}");
        }
        assert!(face("src:local(A),url(data:font/woff2;base64,AA==)").embedded);
        assert!(!face("src:url(data:font/woff2;base64,AA==);src:url(a.ttf)").embedded);
    }

    #[test]
    fn stylesheet_of_a_file() {
        let css = "@font-face{font-family:A}";
        let (text, sheet) =
            Stylesheet::from_file("a.css", format!("\u{feff}{css}").into()).unwrap();
        assert_eq!((text.as_str(), sheet.family.as_str()), (css, "A"));
        for (bytes, expected) in [
            (vec![0xff], "the stylesheet a.css is not UTF-8"),
            (Vec::new(), "the stylesheet a.css has no `@font-face` rule"),
        ] {
            assert_eq!(Stylesheet::from_file("a.css", bytes).unwrap_err(), expected);
        }
    }

    #[test]
    fn names_in_css() {
        assert_eq!(in_css("a\nb"), "a\\a b");
        // Nothing is left that HTML would escape.
        assert_eq!(in_css("&<>'\"/"), r"\26 \3c \3e \27 \22 \2f ");
    }

    /// As browsers compare them: without case, and without more than one
    /// space in a name that has no quotes.
    #[test]
    fn one_family_in_two_spellings() {
        let css = "@font-face{font-family:My  Font}@font-face{font-family:'my font'}";
        assert_eq!(Stylesheet::read(css).unwrap().family, "My Font");
    }

    /// The end of the text closes what is open.
    #[test]
    fn a_rule_without_its_end() {
        let css = "@font-face{src:url(a.woff2);font-family:A";
        let sheet = Stylesheet::read(css).unwrap();
        assert_eq!(sheet.family, "A");
        let css = "@font-face{font-family:A;src:url(a.woff2)";
        let sheet = Stylesheet::read(css).unwrap();
        assert_eq!(sheet.preload.as_deref(), Some("a.woff2"));
    }

    /// The hash in a file's name does what a query is for; with one, the
    /// preload would be another address. Old browsers need that of `eot`.
    #[test]
    fn what_follows_a_file() {
        for (url, expected) in [
            ("a.woff2?v=1", "url(\"N\")"),
            ("a.svg?v=1#x", "url(\"N#x\")"),
            ("a.eot?#iefix", "url(\"N?#iefix\")"),
            ("'a.svg#x\\22 y'", "url(\"N#x\\22 y\")"),
        ] {
            let css = format!("@font-face{{font-family:A;src:url({url})}}");
            let sheet = Stylesheet::read(&css).unwrap();
            let new = sheet.with_files(&css, |_| "N".into());
            assert!(new.contains(expected), "{new}");
        }
    }

    #[test]
    fn errors() {
        for (css, part) in [
            ("", "no `@font-face`"),
            ("body { font-family: A }", "no `@font-face`"),
            ("@font-face { src: url(a.woff2) }", "no `font-family`"),
            (
                "@font-face { font-family: A } @font-face { font-family: 'B C' }",
                "(A, B C)",
            ),
            (
                "@import url(more.css); @font-face { font-family: A }",
                "`@import`",
            ),
        ] {
            let error = Stylesheet::read(css).unwrap_err();
            assert!(error.contains(part), "{css}: {error}");
        }
    }

    /// Nothing that is cut off, or that is no CSS, is a panic.
    #[test]
    fn broken_stylesheets() {
        let css = "@font-face { font-family: 'é\\'; src: url( \"a\\62 .woff2\" ) /* ü */; }";
        for end in (0..=css.len()).filter(|end| css.is_char_boundary(*end)) {
            if let Ok(sheet) = Stylesheet::read(&css[..end]) {
                sheet.with_files(&css[..end], str::to_owned);
            }
        }
    }
}

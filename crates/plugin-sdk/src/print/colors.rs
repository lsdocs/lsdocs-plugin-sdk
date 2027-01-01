//! The colors of print: those of the light mode of render-html's default
//! theme, whose stylesheets `content/_base.scss`, `_code.scss` and
//! `_admonitions.scss` have the same values.

/// A color: red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(
    /// Red.
    pub u8,
    /// Green.
    pub u8,
    /// Blue.
    pub u8,
);

impl Rgb {
    const fn hex(value: u32) -> Self {
        let [_, red, green, blue] = value.to_be_bytes();
        Self(red, green, blue)
    }
}

/// How a piece of code looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// Its color; none: that of the text around it.
    pub color: Option<Rgb>,
    /// Whether it is bold.
    pub bold: bool,
    /// Whether it is in italics.
    pub italic: bool,
}

const COMMENT: Rgb = Rgb::hex(0x6e7781);
const KEYWORD: Rgb = Rgb::hex(0x3f6ec6);
const STRING: Rgb = Rgb::hex(0x1c7d4d);
const CONSTANT: Rgb = Rgb::hex(0xa846b9);
const NAME: Rgb = Rgb::hex(0x6e42c1);
const TAG: Rgb = Rgb::hex(0xd33a2c);
const PARAM: Rgb = Rgb::hex(0xb45c00);
const INVALID: Rgb = Rgb::hex(0xcf222e);

/// The look of each scope: the words it has, in any place, as the theme's
/// class selectors. The first that fits has the color.
const SCOPES: &[(&[&str], Rgb)] = &[
    (&["entity", "name", "tag"], TAG),
    (&["markup", "heading"], KEYWORD),
    (&["variable", "parameter"], PARAM),
    (&["variable", "function"], NAME),
    (&["entity", "name"], NAME),
    (&["constant"], CONSTANT),
    (&["support"], CONSTANT),
    (&["attribute-name"], CONSTANT),
    (&["string"], STRING),
    (&["invalid"], INVALID),
    (&["keyword"], KEYWORD),
    (&["storage"], KEYWORD),
    (&["comment"], COMMENT),
];

/// How code in `scope` (`"comment.line"`) looks; `None` if it looks as what
/// is around it.
pub fn scope_style(scope: &str) -> Option<Style> {
    let has = |words: &[&str]| {
        words
            .iter()
            .all(|word| scope.split('.').any(|part| part == *word))
    };
    let (_, color) = SCOPES.iter().find(|(words, _)| has(words))?;
    Some(Style {
        color: Some(*color),
        bold: has(&["markup", "heading"]),
        italic: has(&["comment"]),
    })
}

/// The color of an admonition of this kind; that of a `note` if the theme
/// has none for it.
pub fn admonition_color(kind: &str) -> Rgb {
    Rgb::hex(match kind {
        "abstract" | "summary" => 0x00b0ff,
        "info" | "important" | "attention" => 0x00b8d4,
        "tip" | "hint" => 0x00bfa5,
        "success" | "versionadded" => 0x00c853,
        "question" => 0x64dd17,
        "warning" | "caution" | "versionchanged" => 0xff9100,
        "failure" | "error" | "deprecated" => 0xff5252,
        "danger" => 0xff1744,
        "bug" => 0xf50057,
        "example" | "todo" => 0x7c4dff,
        "seealso" => 0xab47bc,
        "quote" => 0x9e9e9e,
        _ => 0x448aff,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn scope_colors() {
        for (scope, color) in [
            ("comment.line", 0x6e7781),
            ("keyword", 0x3f6ec6),
            ("storage.type", 0x3f6ec6),
            ("string", 0x1c7d4d),
            ("constant", 0xa846b9),
            ("support", 0xa846b9),
            ("entity.other.attribute-name", 0xa846b9),
            ("entity.name", 0x6e42c1),
            ("variable.function", 0x6e42c1),
            ("entity.name.tag", 0xd33a2c),
            ("variable.parameter", 0xb45c00),
            ("invalid", 0xcf222e),
            ("markup.heading", 0x3f6ec6),
        ] {
            let style = scope_style(scope).unwrap();
            assert_eq!(style.color, Some(Rgb::hex(color)), "{scope}");
            assert_eq!(style.italic, scope.starts_with("comment"), "{scope}");
            assert_eq!(style.bold, scope == "markup.heading", "{scope}");
        }
        assert_eq!(scope_style("punctuation"), None);
        assert_eq!(scope_style("variable"), None);
    }

    #[test]
    fn admonition_colors() {
        for (kind, color) in [
            ("note", Rgb(0x44, 0x8a, 0xff)),
            ("my-own", Rgb(0x44, 0x8a, 0xff)),
            ("warning", Rgb(0xff, 0x91, 0x00)),
            ("danger", Rgb(0xff, 0x17, 0x44)),
            ("tip", Rgb(0x00, 0xbf, 0xa5)),
            ("deprecated", Rgb(0xff, 0x52, 0x52)),
            ("seealso", Rgb(0xab, 0x47, 0xbc)),
            ("quote", Rgb(0x9e, 0x9e, 0x9e)),
        ] {
            assert_eq!(admonition_color(kind), color, "{kind}");
        }
    }
}

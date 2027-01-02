//! What a font setting says.

use std::fmt;

/// The start of a setting for a font of Fontsource.
pub const PREFIX: &str = "fontsource:";

/// A font, as a setting names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// `fontsource:<family>@<version>`.
    Fontsource {
        /// The family as written: its name or its id.
        family: String,
        /// Its id (`roboto-mono`).
        id: String,
        /// None if it is missing, which is an error that says what to write.
        version: Option<String>,
    },
    /// A stylesheet of the project, relative to `lsdocs.toml`.
    Stylesheet(String),
    /// `system`: the fonts of the reader's system.
    System,
    /// The name of a font that the output does not bring along.
    Name(String),
}

/// Why a setting names no font. Its text goes after the setting's name. A
/// renderer may have more to say on what to write instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    /// There is nothing.
    Empty,
    /// The start of a font of Fontsource, without a family.
    NoFamily(String),
    /// The address of another site.
    Address(String),
    /// A file of a font, and not its stylesheet.
    File(String),
    /// A name with a version, but not where it is from.
    Version(String),
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "it is empty"),
            Self::NoFamily(text) => write!(
                f,
                "`{text}` names no font: write `{PREFIX}<family>@<version>`, \
                 e.g. `{PREFIX}Inter@6.0.3`"
            ),
            Self::Address(text) => write!(f, "`{text}` is an address, not a font"),
            Self::File(text) => write!(
                f,
                "`{text}` is a font file: write a stylesheet with a `@font-face` rule for it, \
                 and the stylesheet's path here"
            ),
            Self::Version(text) => write!(
                f,
                "`{text}` has a version: write `{PREFIX}{text}` for a font of Fontsource"
            ),
        }
    }
}

impl std::error::Error for Invalid {}

impl Reference {
    /// Reads a setting.
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Invalid::Empty);
        }
        let start = text.get(..PREFIX.len());
        if start.is_some_and(|start| start.eq_ignore_ascii_case(PREFIX)) {
            let font = &text[PREFIX.len()..];
            let (family, version) = font.rsplit_once('@').unwrap_or((font, ""));
            let (family, version) = (family.trim(), version.trim());
            if family.is_empty() {
                return Err(Invalid::NoFamily(text.to_owned()));
            }
            return Ok(Self::Fontsource {
                family: family.to_owned(),
                id: fontsource_downloader::family_id(family),
                version: (!version.is_empty()).then(|| version.to_owned()),
            });
        }
        if text.contains("://") || text.starts_with("//") {
            return Err(Invalid::Address(text.to_owned()));
        }
        let lower = text.to_ascii_lowercase();
        if [".woff2", ".woff", ".ttf", ".otf", ".eot"]
            .iter()
            .any(|end| lower.ends_with(end))
        {
            return Err(Invalid::File(text.to_owned()));
        }
        if text.contains('@') {
            return Err(Invalid::Version(text.to_owned()));
        }
        Ok(if lower == "system" {
            Self::System
        } else if lower.ends_with(".css") {
            Self::Stylesheet(text.to_owned())
        } else {
            Self::Name(text.to_owned())
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn references() {
        let fontsource = |family: &str, id: &str, version: Option<&str>| Reference::Fontsource {
            family: family.into(),
            id: id.into(),
            version: version.map(Into::into),
        };
        for (text, expected) in [
            (
                "fontsource:Inter@6.0.3",
                fontsource("Inter", "inter", Some("6.0.3")),
            ),
            (
                " fontsource: Roboto Mono @ 6.0.1 ",
                fontsource("Roboto Mono", "roboto-mono", Some("6.0.1")),
            ),
            (
                "fontsource:roboto-mono@6.0.1",
                fontsource("roboto-mono", "roboto-mono", Some("6.0.1")),
            ),
            ("fontsource:Inter", fontsource("Inter", "inter", None)),
            ("fontsource:Inter@", fontsource("Inter", "inter", None)),
            ("Fontsource:Inter", fontsource("Inter", "inter", None)),
            (
                "fonts/mono.css",
                Reference::Stylesheet("fonts/mono.css".into()),
            ),
            ("Mono.CSS", Reference::Stylesheet("Mono.CSS".into())),
            ("system", Reference::System),
            ("System", Reference::System),
            ("Comic Sans MS", Reference::Name("Comic Sans MS".into())),
        ] {
            assert_eq!(Reference::parse(text).unwrap(), expected, "{text}");
        }
        for (text, part) in [
            ("", "empty"),
            ("  ", "empty"),
            ("fontsource:", "`fontsource:Inter@"),
            ("fontsource:@6.0.3", "`fontsource:Inter@"),
            ("https://example.com/a.css", "an address"),
            ("fonts/Inter.WOFF2", "`@font-face`"),
            ("Inter.ttf", "`@font-face`"),
            ("Roboto@6.0.1", "`fontsource:Roboto@6.0.1`"),
            ("//example.com/a.css", "an address"),
        ] {
            let error = Reference::parse(text).unwrap_err().to_string();
            assert!(error.contains(part), "{text}: {error}");
        }
    }
}

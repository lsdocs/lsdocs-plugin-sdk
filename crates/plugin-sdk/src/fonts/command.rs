//! The command `fonts`: lists the fonts of an output, or updates their
//! versions in the settings file.

use std::cmp::Ordering;
use std::ops::Range;
use std::path::Path;

use toml::de::{DeTable, DeValue};

use super::reference::Reference;
use super::source::{Fontsource, Kind};

/// What an output has if a setting is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preset {
    /// What the setting could say as well.
    Setting {
        /// As it is written in a settings file.
        value: String,
        /// Whether the output has the font's files without a download.
        shipped: bool,
    },
    /// A font that no setting names, such as that of TeX.
    Other(String),
}

/// The command `fonts` of an output, for
/// [`Plugin::command_for_each`](crate::Plugin::command_for_each).
pub struct Fonts<'a> {
    /// What readers call the output, in its command's text: `site`, `book`.
    pub output: &'a str,
    /// The font settings, and what there is without them.
    pub settings: &'a [(String, Preset)],
    /// The table of the settings file that has them, if they are in one.
    pub table: Option<&'a str>,
    /// The settings file. There may be none.
    pub file: &'a Path,
    /// The form of the fonts that the output takes.
    pub kind: Kind,
    /// Reads a setting: [`Reference::parse`], with what the output has to say
    /// about a setting that it cannot use.
    pub parse: &'a dyn Fn(&str) -> Result<Reference, String>,
    /// Has the newest versions.
    pub net: &'a dyn Fontsource,
}

/// A version that was written into the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    /// The font's family, as it is written there.
    family: String,
    /// The version before, if there was one.
    old: Option<String>,
    /// The newest version.
    new: String,
}

/// A font setting in the text of a settings file.
struct Written {
    setting: String,
    value: String,
    /// Where the value is in the text, with its quotes.
    at: Range<usize>,
}

/// The font settings `names` in the text of a settings file, in the order
/// of the text. They are in `table`, or else at the top.
fn written<'a>(
    text: &str,
    table: Option<&str>,
    names: impl Iterator<Item = &'a String>,
) -> Result<Vec<Written>, String> {
    let file = DeTable::parse(text).map_err(|e| e.to_string())?;
    let settings = match table.map(|table| file.get_ref().get(table).map(|value| value.get_ref())) {
        None => file.get_ref(),
        Some(Some(DeValue::Table(settings))) => settings,
        Some(_) => return Ok(Vec::new()),
    };
    let mut written = Vec::new();
    for name in names {
        if let Some(value) = settings.get(name.as_str())
            && let DeValue::String(string) = value.get_ref()
        {
            written.push(Written {
                setting: name.clone(),
                value: string.to_string(),
                at: value.span(),
            });
        }
    }
    written.sort_by_key(|setting| setting.at.start);
    Ok(written)
}

/// `text`, a settings file, with the newest version in each font of
/// Fontsource that is in `written`, and what changed. Everything else stays
/// as it is. `newest` has the newest version of a family.
fn updated(
    text: &str,
    written: Vec<Written>,
    parse: &dyn Fn(&str) -> Result<Reference, String>,
    newest: &dyn Fn(&str) -> Result<String, String>,
) -> Result<(String, Vec<Change>), String> {
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    let mut changes = Vec::new();
    for setting in written {
        let error = |error: String| format!("{}: {error}", setting.setting);
        let Reference::Fontsource {
            family, version, ..
        } = parse(&setting.value).map_err(error)?
        else {
            continue;
        };
        let new = newest(&family).map_err(error)?;
        if version.as_deref().is_some_and(|old| !is_newer(&new, old)) {
            continue;
        }
        let literal = text.get(setting.at.clone()).unwrap_or_default();
        out.push_str(&text[from..setting.at.start]);
        out.push_str(&with_version(literal, &setting.value, &new));
        from = setting.at.end;
        changes.push(Change {
            family,
            old: version,
            new,
        });
    }
    out.push_str(&text[from..]);
    Ok((out, changes))
}

/// The string `literal`, which says `value`, with another version.
fn with_version(literal: &str, value: &str, version: &str) -> String {
    let family = value.rsplit_once('@').map_or(value, |(family, _)| family);
    let new = format!("{}@{version}", family.trim_end());
    match literal.split_once(value) {
        Some((before, after)) => format!("{before}{new}{after}"),
        // It has escapes.
        None => toml::Value::String(new).to_string(),
    }
}

/// Whether the version `new` comes after `old`.
fn is_newer(new: &str, old: &str) -> bool {
    let parts = |version: &str| {
        let version = version.split('+').next().unwrap_or_default();
        let (numbers, pre) = match version.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre.to_owned())),
            None => (version, None),
        };
        let numbers: Option<Vec<u64>> = numbers.split('.').map(|n| n.parse().ok()).collect();
        numbers.map(|numbers| (numbers, pre))
    };
    match (parts(new), parts(old)) {
        (Some((new, new_pre)), Some((old, old_pre))) => match new.cmp(&old) {
            // `7.0.0` comes after `7.0.0-beta.1`.
            Ordering::Equal => new_pre.is_none() && old_pre.is_some(),
            order => order == Ordering::Greater,
        },
        // What is no version is none to keep.
        (_, old) => old.is_none(),
    }
}

impl Fonts<'_> {
    /// Runs the command. Returns what to print and the exit code, or what
    /// went wrong.
    pub fn run(&self, args: &[String]) -> Result<(String, i32), String> {
        let usage = format!(
            "Lists the {}'s fonts, and which have newer versions.\n\n\
             Usage: lsdocs fonts [update]\n\n  \
             update    Write the newest versions into the settings file\n",
            self.output
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let update = match args[..] {
            [] => false,
            ["update"] => true,
            ["-h" | "--help"] | ["update", "-h" | "--help"] => return Ok((usage, 0)),
            _ => return Err(format!("unknown arguments: {}\n\n{usage}", args.join(" "))),
        };
        let shown = self.file.display();
        let text = match std::fs::read_to_string(self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read {shown}: {e}")),
        };
        let in_file = |error: String| format!("{shown}: {error}");
        let names = self.settings.iter().map(|(name, _)| name);
        let written = written(&text, self.table, names).map_err(in_file)?;
        if !update {
            let (lines, complete) = self.list(&written).map_err(in_file)?;
            return Ok((lines, i32::from(!complete)));
        }
        let newest = |family: &str| {
            let newest = self.net.newest(family, self.kind);
            newest.map_err(|e| e.message().to_owned())
        };
        let (new, changes) = updated(&text, written, self.parse, &newest).map_err(in_file)?;
        if changes.is_empty() {
            return Ok(("No font in the settings has a newer version.\n".into(), 0));
        }
        std::fs::write(self.file, new).map_err(|e| format!("cannot write {shown}: {e}"))?;
        let lines = changes.iter().map(|change| {
            let old = change.old.as_deref().unwrap_or("no version");
            format!("{shown}: {} {old} -> {}\n", change.family, change.new)
        });
        Ok((lines.collect(), 0))
    }

    /// The font settings, one a line: the setting, the font, and what there
    /// is to know. Also whether all that had to be asked was answered.
    fn list(&self, written: &[Written]) -> Result<(String, bool), String> {
        let mut complete = true;
        let mut rows = Vec::new();
        for (name, preset) in self.settings {
            let given = written.iter().find(|setting| setting.setting == *name);
            let (value, shipped) = match (given, preset) {
                (Some(setting), _) => (&setting.value, false),
                (None, Preset::Setting { value, shipped }) => (value, *shipped),
                (None, Preset::Other(font)) => {
                    rows.push((name, font.clone(), "the default".into()));
                    continue;
                }
            };
            let reference = (self.parse)(value).map_err(|e| format!("{name}: {e}"))?;
            let (font, about) = match reference {
                Reference::System => ("system".into(), "the reader's system fonts".into()),
                Reference::Name(font) => (font, format!("not part of the {}", self.output)),
                Reference::Stylesheet(path) => (path, "of the project".into()),
                Reference::Fontsource {
                    family, version, ..
                } => {
                    let about = if shipped {
                        "shipped with the theme".into()
                    } else {
                        match (self.net.newest(&family, self.kind), &version) {
                            (Err(error), _) => {
                                complete = false;
                                format!("newest version unknown: {}", error.message())
                            }
                            (Ok(newest), None) => {
                                format!("needs a version: {newest} is the newest")
                            }
                            (Ok(newest), Some(version)) if is_newer(&newest, version) => {
                                format!("{newest} is out")
                            }
                            (Ok(_), Some(_)) => "up to date".into(),
                        }
                    };
                    let version = version.map(|version| format!(" {version}"));
                    (format!("{family}{}", version.unwrap_or_default()), about)
                }
            };
            rows.push((name, font, about));
        }
        let width = |of: &dyn Fn(&(&String, String, String)) -> usize| rows.iter().map(of).max();
        let names = width(&|row| row.0.chars().count()).unwrap_or_default();
        let fonts = width(&|row| row.1.chars().count()).unwrap_or_default();
        let lines = rows
            .iter()
            .map(|(name, font, about)| format!("{name:names$}  {font:fonts$}  {about}\n"));
        Ok((lines.collect(), complete))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::path::PathBuf;

    use super::super::source::Failure;
    use super::*;

    /// Knows the newest versions of two fonts.
    struct Newest;
    impl Fontsource for Newest {
        fn whole_font(&self, _: &str, _: &str, _: Kind) -> Result<PathBuf, Failure> {
            Err(Failure::Failed("no command downloads a font".into()))
        }
        fn newest(&self, family: &str, kind: Kind) -> Result<String, Failure> {
            assert_eq!(kind, Kind::Static);
            match family {
                "Inter" | "Fira Code" => Ok("6.10.0".into()),
                _ => Err(Failure::Missing(format!("no family '{family}'"))),
            }
        }
    }

    /// The text of a settings file with a table `theme_settings`, updated.
    fn update_text(text: &str) -> Result<(String, Vec<Change>), String> {
        update_in(Some("theme_settings"), text)
    }

    fn update_in(table: Option<&str>, text: &str) -> Result<(String, Vec<Change>), String> {
        let newest = |family: &str| {
            let newest = Newest.newest(family, Kind::Static);
            newest.map_err(|error| error.message().into())
        };
        let names = ["font_text".to_owned(), "font_code".to_owned()];
        updated(text, written(text, table, names.iter())?, &parse, &newest)
    }

    /// For an output without the fonts of a system.
    fn parse(text: &str) -> Result<Reference, String> {
        match Reference::parse(text).map_err(|e| e.to_string())? {
            Reference::System => Err("a book has no system".into()),
            reference => Ok(reference),
        }
    }

    /// Runs the command for an output with three settings.
    fn run(given: &[&str], file: &Path) -> Result<(String, i32), String> {
        let setting = |value: &str, shipped| Preset::Setting {
            value: value.into(),
            shipped,
        };
        let settings = [
            ("font_text", setting("fontsource:Roboto@6.0.1", true)),
            ("font_code", setting("fontsource:Fira Code@6.0.1", false)),
            ("font_math", Preset::Other("Latin Modern Math".into())),
        ];
        let fonts = Fonts {
            output: "book",
            settings: &settings.map(|(name, preset)| (name.to_owned(), preset)),
            table: Some("theme_settings"),
            file,
            kind: Kind::Static,
            parse: &parse,
            net: &Newest,
        };
        fonts.run(&args(given))
    }

    fn settings(label: &str, text: &str) -> PathBuf {
        let name = format!("lsdocs-font-command-{label}-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, text).unwrap();
        file
    }

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn versions_are_updated_in_place() {
        let text = "# fontsource:Inter@6.0.3 is what we had\r\n\
                    footer = \"fontsource:Inter@6.0.3\"\r\n\r\n\
                    [theme_settings] # \u{fc}\r\n\
                    font_code   =   'fontsource:Fira Code@6.9.1'\t# a comment: @6.0.3\r\n\
                    footer = \"fontsource:Inter@6.0.3\"\r\n\
                    font_text = \"fontsource:Inter@6.0.3\" # fontsource:Inter@6.0.3";
        let (new, changes) = update_text(text).unwrap();
        assert_eq!(
            new,
            text.replace("Code@6.9.1", "Code@6.10.0").replace(
                "font_text = \"fontsource:Inter@6.0.3\"",
                "font_text = \"fontsource:Inter@6.10.0\""
            )
        );
        let change = |family: &str, old: &str| Change {
            family: family.into(),
            old: Some(old.into()),
            new: "6.10.0".into(),
        };
        assert_eq!(
            changes,
            [change("Fira Code", "6.9.1"), change("Inter", "6.0.3")]
        );
        assert_eq!(update_text(&new).unwrap(), (new, vec![]));
    }

    /// Settings of a plugin without themes, and not those of a table.
    #[test]
    fn settings_without_a_table() {
        let text = "font_text = \"fontsource:Inter@6.0.3\" # x\n\
                    [other]\nfont_code = \"fontsource:Inter@6.0.3\"\n";
        let (new, changes) = update_in(None, text).unwrap();
        assert_eq!(new, text.replacen("6.0.3", "6.10.0", 1));
        assert_eq!(changes.len(), 1);
        // And those of a table, not at the top.
        assert!(update_text(text).unwrap().1.is_empty());
    }

    /// The other ways to write a table and a string.
    #[test]
    fn other_forms_of_settings() {
        for (text, expected) in [
            (
                "theme_settings = { font_text = \"fontsource:Inter@6.0.3\", footer = \"\" }",
                "theme_settings = { font_text = \"fontsource:Inter@6.10.0\", footer = \"\" }",
            ),
            (
                "theme_settings.font_text = '''fontsource:Inter@6.0.3'''",
                "theme_settings.font_text = '''fontsource:Inter@6.10.0'''",
            ),
            (
                "theme_settings.font_text = \"fontsource:\\u0049nter@6.0.3\"",
                "theme_settings.font_text = \"fontsource:Inter@6.10.0\"",
            ),
            (
                "\u{feff}theme_settings.font_text = \"fontsource:Inter@6.0.3\"",
                "\u{feff}theme_settings.font_text = \"fontsource:Inter@6.10.0\"",
            ),
        ] {
            assert_eq!(update_text(text).unwrap().0, expected);
        }
    }

    #[test]
    fn a_missing_version_is_added() {
        for written in [
            "fontsource:Inter",
            "fontsource:Inter@",
            "fontsource:Inter @ ",
        ] {
            let text = format!("[theme_settings]\nfont_text = \"{written}\"\n");
            let (new, changes) = update_text(&text).unwrap();
            assert_eq!(
                new,
                "[theme_settings]\nfont_text = \"fontsource:Inter@6.10.0\"\n"
            );
            assert_eq!(changes[0].old, None);
        }
    }

    #[test]
    fn a_newer_version_than_the_newest_stays() {
        let update = |version: &str| {
            let text = format!("theme_settings.font_text = \"fontsource:Inter@{version}\"");
            !update_text(&text).unwrap().1.is_empty()
        };
        for version in ["6.10.0", "6.10.1", "7.0.0-beta.1", "6.10.0+build"] {
            assert!(!update(version), "{version}");
        }
        for version in ["6.9.99", "6.10.0-beta.1", "latest", "6"] {
            assert!(update(version), "{version}");
        }
    }

    #[test]
    fn a_family_that_is_not_found_changes_nothing() {
        let text = "[theme_settings]\nfont_text = \"fontsource:Inter@6.0.3\"\n\
                    font_code = \"fontsource:Nothing@1.0.0\"\n";
        let file = settings("missing", text);
        let error = run(&["update"], &file).unwrap_err();
        assert!(error.contains("font_code: no family 'Nothing'"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn update_writes_the_file() {
        let file = settings("update", "theme_settings.font_text = \"fontsource:Inter\"");
        let (out, code) = run(&["update"], &file).unwrap();
        assert_eq!(code, 0);
        assert!(out.ends_with(": Inter no version -> 6.10.0\n"), "{out}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            "theme_settings.font_text = \"fontsource:Inter@6.10.0\""
        );
        let (out, code) = run(&["update"], &file).unwrap();
        assert_eq!((out.contains("No font"), code), (true, 0));
    }

    #[test]
    fn list_shows_each_setting() {
        for (text, lines, code) in [
            (
                "",
                "font_text  Roboto 6.0.1       shipped with the theme\n\
                 font_code  Fira Code 6.0.1    6.10.0 is out\n\
                 font_math  Latin Modern Math  the default\n",
                0,
            ),
            (
                "[theme_settings]\nfont_text = \"fontsource:Inter@6.10.0\"\nfont_code = \"a/b.css\"\nfont_math = \"Asana\"",
                "font_text  Inter 6.10.0  up to date\n\
                 font_code  a/b.css       of the project\n\
                 font_math  Asana         not part of the book\n",
                0,
            ),
            (
                "[theme_settings]\nfont_text = \"fontsource:Inter\"\nfont_code = \"fontsource:No@1.0\"\nfont_math = \"Consolas\"",
                "font_text  Inter     needs a version: 6.10.0 is the newest\n\
                 font_code  No 1.0    newest version unknown: no family 'No'\n\
                 font_math  Consolas  not part of the book\n",
                1,
            ),
        ] {
            let file = settings("list", text);
            assert_eq!(run(&[], &file).unwrap(), (lines.to_owned(), code));
        }
        // No settings file.
        let (lines, _) = run(&[], Path::new("none.toml")).unwrap();
        assert!(lines.contains("shipped with the theme"), "{lines}");
        for (font, expected) in [("", "it is empty"), ("system", "a book has no system")] {
            let text = format!("theme_settings.font_text = '{font}'");
            let file = settings("wrong", &text);
            for args in [&[][..], &["update"]] {
                let error = run(args, &file).unwrap_err();
                let expected = format!(": font_text: {expected}");
                assert!(error.ends_with(&expected), "{error}");
            }
        }
    }

    #[test]
    fn unknown_arguments_are_an_error() {
        for wrong in [&["upgrade"][..], &["update", "Inter"], &["--all"]] {
            let error = run(wrong, Path::new("x")).unwrap_err();
            assert!(error.contains(&wrong.join(" ")), "{error}");
            assert!(error.contains("Usage: lsdocs fonts"), "{error}");
        }
        let (help, code) = run(&["--help"], Path::new("x")).unwrap();
        assert!(help.contains("Usage: lsdocs fonts") && code == 0);
    }
}

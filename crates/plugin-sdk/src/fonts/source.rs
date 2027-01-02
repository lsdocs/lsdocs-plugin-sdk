//! Where the files of a font are: in the cache, at Fontsource or in the
//! project.

use std::path::{Path, PathBuf};
use std::sync::Once;

use fontsource_downloader::{FontSourceClient, error::FontSourceError};

use super::reference::{PREFIX, Reference};
use super::stylesheet::Stylesheet;

/// Which form of a font of Fontsource an output takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The variable font, with all weights in one file, if the family has
    /// one. Else the static one.
    Variable,
    /// A file for each of the weights regular and bold.
    Static,
}

/// Why Fontsource gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// It has no such font, or no such version.
    Missing(String),
    /// It was not reached, or its answer was of no use.
    Failed(String),
}

impl Failure {
    /// What went wrong.
    pub fn message(&self) -> &str {
        match self {
            Self::Missing(message) | Self::Failed(message) => message,
        }
    }
}

/// Where fonts that are not in the cache come from.
pub trait Fontsource: Send + Sync {
    /// The directory of a whole font, with `<id>.css`, its files and its
    /// `LICENSE`.
    fn whole_font(&self, family: &str, version: &str, kind: Kind) -> Result<PathBuf, Failure>;
    /// The newest version of a font.
    fn newest(&self, family: &str, kind: Kind) -> Result<String, Failure>;
}

/// Where the fonts from Fontsource are kept, below the project's directory.
pub fn cache_dir(root: &Path) -> PathBuf {
    root.join(".lsdocs-cache/fonts")
}

/// Finds fonts of Fontsource for an output.
#[derive(Clone, Copy)]
pub struct Finder<'a> {
    /// The project's directory, which has the cache.
    pub root: &'a Path,
    /// Where fonts that are not in the cache come from.
    pub net: &'a dyn Fontsource,
    /// The form that the output takes.
    pub kind: Kind,
    /// The address of the docs that say how to keep a font in the project.
    pub guide: &'a str,
}

impl Finder<'_> {
    /// The directory of a font, with `<id>.css`, the files it names and a
    /// `LICENSE`. The arguments are those of
    /// [`Reference::Fontsource`]. Only what the cache has not is asked of
    /// the network. Errors go after the setting's name.
    pub fn directory(
        &self,
        family: &str,
        id: &str,
        version: Option<&str>,
    ) -> Result<PathBuf, String> {
        let Some(version) = version else {
            return Err(match self.net.newest(family, self.kind) {
                Ok(newest) => format!(
                    "`{PREFIX}{family}` needs a version: write `{PREFIX}{family}@{newest}`, \
                     or run `lsdocs fonts update`"
                ),
                Err(error) => format!(
                    "`{PREFIX}{family}` needs a version: write `{PREFIX}{family}@<version>`. \
                     The newest one is unknown: {}",
                    error.message()
                ),
            });
        };
        // Neither leaves the cache.
        let plain = |text: &str| {
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
            text.starts_with(|c: char| c.is_ascii_alphanumeric())
                && !text.ends_with('.')
                && text.chars().all(plain)
        };
        // As fontsource_downloader has them.
        let cache = match self.kind {
            Kind::Variable => cache_dir(self.root),
            Kind::Static => cache_dir(self.root).join("static"),
        };
        let cached = cache.join(format!("{id}@{version}"));
        if plain(id) && plain(version) && cached.join(format!("{id}.css")).is_file() {
            return Ok(cached);
        }
        let found = self.net.whole_font(family, version, self.kind);
        found.map_err(|error| match error {
            Failure::Missing(message) => message,
            Failure::Failed(message) => format!(
                "cannot download {family} {version} from Fontsource ({message}). \
                 To build without a network, keep the font in the project: {}",
                self.guide
            ),
        })
    }
}

/// The bytes of a file, or an error that names it.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Where the license of the font of a stylesheet of the project is, if it has
/// one: in the file `LICENSE` beside the stylesheet, as in a directory that
/// was copied from the cache. In the project's own directory, that file is the
/// project's.
pub fn license(stylesheet: &Path, root: &Path) -> Option<PathBuf> {
    let dir = stylesheet.parent().filter(|dir| *dir != root)?;
    Some(dir.join("LICENSE"))
}

/// The files that the font of a setting is read from, if it is a stylesheet
/// of the project: a change of one changes the output. The first is the
/// stylesheet. Its [`license`] is among them, there or not.
pub fn watched(reference: &Reference, root: &Path) -> Vec<PathBuf> {
    let Reference::Stylesheet(path) = reference else {
        return Vec::new();
    };
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
    let full = root.join(path);
    let bytes = std::fs::read(&full).unwrap_or_default();
    let (_, sheet) = Stylesheet::from_file(path, bytes).unwrap_or_default();
    let dir = full.parent().unwrap_or(&root);
    let files = sheet
        .files()
        .into_iter()
        .map(|file| dir.join(decoded(file)));
    let files: Vec<PathBuf> = files.collect();
    let license = license(&full, &root);
    [full].into_iter().chain(license).chain(files).collect()
}

/// The path that a relative URL names: `My%20Font.woff2` is `My Font.woff2`.
pub fn decoded(url: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = url.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .filter(|code| first == b'%' && code.iter().all(u8::is_ascii_hexdigit))
            .and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok());
        bytes.push(code.unwrap_or(first));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(bytes).unwrap_or_else(|_| url.to_owned())
}

/// Fontsource itself. What it gives is kept in a directory.
pub struct Online {
    cache: PathBuf,
}

impl Online {
    /// For the project in `root`.
    pub fn new(root: &Path) -> Self {
        Self {
            cache: cache_dir(root),
        }
    }

    /// Runs `ask` with a client, on a thread of its own: this may be called
    /// inside of a runtime, which cannot wait for another.
    fn run<T: Send>(
        &self,
        ask: impl AsyncFnOnce(FontSourceClient) -> Result<T, FontSourceError> + Send,
    ) -> Result<T, Failure> {
        static PROVIDER: Once = Once::new();
        PROVIDER.call_once(|| {
            // ring, which lsdocs has already, and not aws-lc, which needs more
            // tools to build and has what protects secrets from quantum
            // computers: font files are public.
            #[allow(deprecated)]
            let provider = rustls::crypto::ring::default_provider();
            // An error says that the program has one already.
            let _ = provider.install_default();
        });
        let work = || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| Failure::Failed(e.to_string()))?;
            runtime.block_on(async {
                let client = FontSourceClient::with_cache_root(&self.cache).map_err(failure)?;
                ask(client).await.map_err(failure)
            })
        };
        std::thread::scope(|scope| scope.spawn(work).join())
            .unwrap_or_else(|_| Err(Failure::Failed("the download stopped".into())))
    }
}

impl Fontsource for Online {
    fn whole_font(&self, family: &str, version: &str, kind: Kind) -> Result<PathBuf, Failure> {
        self.run(async |client| match kind {
            Kind::Variable => client.whole_font(family, version).await,
            Kind::Static => client.whole_static_font(family, version).await,
        })
    }

    fn newest(&self, family: &str, kind: Kind) -> Result<String, Failure> {
        self.run(async |client| match kind {
            Kind::Variable => client.newest_version(family).await,
            Kind::Static => client.newest_static_version(family).await,
        })
    }
}

/// An error of the library, with its first cause. Those between repeat the
/// address.
fn failure(error: FontSourceError) -> Failure {
    let first = std::error::Error::source(&error);
    let first = std::iter::successors(first, |error| error.source()).last();
    let message = match first {
        Some(first) => format!("{error}: {first}"),
        None => error.to_string(),
    };
    match error {
        FontSourceError::FontFamilyNotFound { .. } | FontSourceError::VersionNotFound { .. } => {
            Failure::Missing(message)
        }
        _ => Failure::Failed(message),
    }
}

/// No network: fonts are in the cache or in the project.
pub struct Offline;

impl Fontsource for Offline {
    fn whole_font(&self, _: &str, _: &str, _: Kind) -> Result<PathBuf, Failure> {
        Err(Failure::Failed("there is no network here".into()))
    }

    fn newest(&self, _: &str, _: Kind) -> Result<String, Failure> {
        Err(Failure::Failed("there is no network here".into()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    const GUIDE: &str = "https://example.org/fonts";

    /// No test may ask for a font.
    struct Unused;
    impl Fontsource for Unused {
        fn whole_font(&self, family: &str, version: &str, _: Kind) -> Result<PathBuf, Failure> {
            panic!("asked for {family} {version}")
        }
        fn newest(&self, family: &str, _: Kind) -> Result<String, Failure> {
            panic!("asked for {family}")
        }
    }

    /// Gives one answer to each question, for static fonts only.
    struct Answer(Result<PathBuf, Failure>, Result<String, Failure>);
    impl Fontsource for Answer {
        fn whole_font(&self, _: &str, _: &str, kind: Kind) -> Result<PathBuf, Failure> {
            assert_eq!(kind, Kind::Static);
            self.0.clone()
        }
        fn newest(&self, _: &str, kind: Kind) -> Result<String, Failure> {
            assert_eq!(kind, Kind::Static);
            self.1.clone()
        }
    }

    fn temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lsdocs-fonts-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn get(text: &str, root: &Path, kind: Kind, net: &dyn Fontsource) -> Result<PathBuf, String> {
        let Reference::Fontsource {
            family,
            id,
            version,
        } = Reference::parse(text).unwrap()
        else {
            panic!("{text} is not of Fontsource")
        };
        let guide = GUIDE;
        let finder = Finder {
            root,
            net,
            kind,
            guide,
        };
        finder.directory(&family, &id, version.as_deref())
    }

    /// Both forms of a version may be in the cache.
    #[test]
    fn cached_font_needs_no_network() {
        let root = temp("cached");
        for (kind, dir) in [
            (Kind::Variable, "inter@6.0.3"),
            (Kind::Static, "static/inter@6.0.3"),
        ] {
            let dir = cache_dir(&root).join(dir);
            let error = get("fontsource:Inter@6.0.3", &root, kind, &Offline).unwrap_err();
            assert!(error.contains("no network"), "{error}");
            write(&dir.join("inter.css"), "");
            for text in ["fontsource:Inter@6.0.3", "fontsource:inter@6.0.3"] {
                assert_eq!(get(text, &root, kind, &Unused).unwrap(), dir);
            }
        }
    }

    #[test]
    fn downloaded_font() {
        let root = temp("downloaded");
        let net = Answer(Ok(root.join("somewhere")), Ok(String::new()));
        let dir = get("fontsource:Inter@6.0.3", &root, Kind::Static, &net).unwrap();
        assert_eq!(dir, root.join("somewhere"));
    }

    /// What is written into a setting names no other place on the disk.
    #[test]
    fn versions_do_not_leave_the_cache() {
        let root = temp("leave");
        write(&cache_dir(&root).join("static/inter@1/inter.css"), "");
        write(&root.join("x/inter.css"), "");
        let gone = Failure::Missing("no such version".into());
        let net = Answer(Err(gone.clone()), Err(gone));
        for text in [
            "fontsource:Inter@1/../inter@1",
            "fontsource:Inter@1/../../../../x",
        ] {
            let error = get(text, &root, Kind::Static, &net).unwrap_err();
            assert_eq!(error, "no such version");
        }
    }

    #[test]
    fn a_stylesheet_and_its_files_are_watched() {
        let root = temp("watched");
        write(
            &root.join("fonts/My Mono.css"),
            "\u{feff}@font-face{font-family:Mono;src:url(../shared/My%20Mono.woff2?v=1),url('b/x.woff')}",
        );
        write(&root.join("shared/My Mono.woff2"), "A");
        write(&root.join("fonts/b/x.woff"), "B");
        let reference = Reference::parse("fonts/My Mono.css").unwrap();
        let files = watched(&reference, &root);
        assert_eq!(files.len(), 4);
        // Its license is watched before it is there.
        assert_eq!(files[1].file_name().unwrap(), "LICENSE");
        for path in files.iter().filter(|path| !path.ends_with("LICENSE")) {
            assert!(path.is_absolute() && path.is_file(), "{}", path.display());
        }
        // That in the project's directory is the project's.
        for path in ["mono.css", "./mono.css"] {
            let reference = Reference::parse(path).unwrap();
            assert_eq!(watched(&reference, &root).len(), 1, "{path}");
        }
        for other in ["system", "Inter", "fontsource:Inter@6.0.3"] {
            assert!(watched(&Reference::parse(other).unwrap(), &root).is_empty());
        }
    }

    #[test]
    fn missing_version_names_the_newest() {
        let net = Answer(Ok(PathBuf::new()), Ok("6.1.0".into()));
        assert_eq!(
            get("fontsource:Inter", Path::new("x"), Kind::Static, &net).unwrap_err(),
            "`fontsource:Inter` needs a version: write `fontsource:Inter@6.1.0`, \
             or run `lsdocs fonts update`"
        );
    }

    #[test]
    fn missing_version_without_a_network() {
        let error = get("fontsource:Inter", Path::new("x"), Kind::Static, &Offline).unwrap_err();
        assert!(error.contains("`fontsource:Inter@<version>`"), "{error}");
        assert!(error.contains("no network"), "{error}");
    }

    #[test]
    fn failed_download_names_the_guide() {
        let get = |version: &str, net: &dyn Fontsource| {
            let text = format!("fontsource:Inter@{version}");
            get(&text, Path::new("x"), Kind::Static, net).unwrap_err()
        };
        let error = get("6.0.3", &Offline);
        assert!(error.contains("cannot download Inter 6.0.3"), "{error}");
        assert!(error.contains("(there is no network here)"), "{error}");
        assert!(error.ends_with(GUIDE), "{error}");
        // The network is no help if there is no such version.
        let gone = Failure::Missing("the newest is 6.1.0".into());
        let net = Answer(Err(gone.clone()), Err(gone));
        assert_eq!(get("9.0.0", &net), "the newest is 6.1.0");
    }

    /// The library keeps its fonts where a [`Finder`] looks for them.
    #[test]
    fn online_has_the_same_cache() {
        let root = temp("same");
        for (kind, dir) in [
            (Kind::Variable, "inter@6.0.3"),
            (Kind::Static, "static/inter@6.0.3"),
        ] {
            let dir = cache_dir(&root).join(dir);
            write(&dir.join("inter.css"), "");
            let online = Online::new(&root);
            assert_eq!(online.whole_font("Inter", "6.0.3", kind), Ok(dir));
        }
    }

    /// The thread, its runtime and the TLS provider work, inside of a
    /// runtime too: the family is refused before anything is asked.
    #[tokio::test]
    async fn online_inside_a_runtime() {
        let root = temp("online");
        for kind in [Kind::Variable, Kind::Static] {
            let error = Online::new(&root).newest("../x", kind).unwrap_err();
            assert!(matches!(error, Failure::Missing(_)), "{error:?}");
        }
    }
}

//! Fonts that an output brings along, for renderers: what a setting such as
//! `font_text = "fontsource:Inter@6.0.3"` says, where the font's files are,
//! and the command that updates its version. With the feature `fonts`.
//!
//! Every font with files is a stylesheet with `@font-face` rules beside the
//! files it names: one from Fontsource, or one of the project. A renderer
//!
//! 1. reads a setting with [`Reference::parse`],
//! 2. finds the directory of a font of Fontsource with a [`Finder`],
//! 3. reads its [`Stylesheet`], and the files that it takes from it (those of
//!    Fontsource are `woff2` files, which [`woff2_to_ttf`] converts), and
//! 4. offers the command `fonts` with [`command::Fonts`]. More than one
//!    output of a project may have it:
//!    [`Plugin::command_for_each`](crate::Plugin::command_for_each).
//!
//! Tests use [`Offline`], or a [`Fontsource`] of their own, not [`Online`].

pub mod command;
mod reference;
mod source;
mod stylesheet;

/// Converts a `woff2` file into the font it holds, for outputs other than
/// HTML: a `ttf` file, or an `otf` file, which starts with `OTTO`. None if it
/// is no such file.
pub use fontsource_downloader::woff2_to_ttf;
pub use reference::{Invalid, PREFIX, Reference};
pub use source::{
    Failure, Finder, Fontsource, Kind, Offline, Online, cache_dir, decoded, license, read, watched,
};
pub use stylesheet::{Face, Stylesheet, in_css};

//! Fonts that an output brings along, for renderers: what a setting such as
//! `font_text = "fontsource:Inter@6.0.3"` says, where the font's files are,
//! and the command that updates its version. With the feature `fonts`.
//!
//! Every font with files is a stylesheet with `@font-face` rules beside the
//! files it names: one from Fontsource, or one of the project. A renderer
//!
//! 1. reads a setting with [`Reference::parse`],
//! 2. finds the directory of a font of Fontsource with a [`Finder`],
//! 3. reads its [`Stylesheet`], and the files that it takes from it, and
//! 4. offers the command `fonts` with [`command::Fonts`]. More than one
//!    output of a project may have it:
//!    [`Plugin::command_for_each`](crate::Plugin::command_for_each).
//!
//! Tests use [`Offline`], or a [`Fontsource`] of their own, not [`Online`].

pub mod command;
mod reference;
mod source;
mod stylesheet;

pub use reference::{Invalid, PREFIX, Reference};
pub use source::{
    Failure, Finder, Fontsource, Kind, Offline, Online, cache_dir, decoded, read, watched,
};
pub use stylesheet::{Face, Stylesheet, in_css};

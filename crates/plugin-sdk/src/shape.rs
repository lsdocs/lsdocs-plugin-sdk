//! Shapes of collection entries, from Rust types.
//!
//! A type that implements [`Shaped`] knows its [`Shape`]: the SDK puts it
//! in the hook's declaration when the hook reads or writes a
//! [`Collection`](crate::Collection) of that type. Derive it with
//! [`#[derive(Shape)]`](crate::Shape):
//!
//! ```
//! use lsdocs_plugin_sdk::Shape;
//! use lsdocs_plugin_sdk::shape::{File, Shaped};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Shape)]
//! struct Icon {
//!     name: String,
//!     file: File,
//!     license: Option<String>,
//! }
//!
//! let shape = serde_json::to_value(Icon::shape()).unwrap();
//! assert_eq!(shape["record"]["license"], serde_json::json!({"optional": "string"}));
//! ```
//!
//! Serde attributes that change the encoding beyond renaming are
//! refused, since the shape would not describe the value:
//!
//! ```compile_fail
//! use lsdocs_plugin_sdk::Shape;
//! #[derive(serde::Serialize, Shape)]
//! struct Outer {
//!     #[serde(flatten)]
//!     inner: std::collections::BTreeMap<String, String>,
//! }
//! ```
//!
//! The protocol's types that need more than a Rust type to say what they
//! are ([`File`], [`OutputPath`], [`Source`], [`Target`], [`Inline`],
//! [`Blocks`]) are newtypes here.

use std::collections::{BTreeMap, HashMap};

use lsdocs_protocol::doctree::{LinkTarget, Node, Value};
pub use lsdocs_protocol::shape::{CompoundShape, Field, NamedShape, Shape};
use lsdocs_protocol::{FileContent, FileEntry, RenderedPage, files_shape, pages_shape};
use serde::{Deserialize, Serialize};

/// A type with a [`Shape`]: what its values look like on the wire.
pub trait Shaped {
    /// The type's shape.
    fn shape() -> Shape;

    /// Whether a value may be missing, as `Option<T>`'s may. A record
    /// field of such a type is optional.
    fn optional() -> bool {
        false
    }
}

macro_rules! named {
    ($shape:ident: $($ty:ty),*) => {$(
        impl Shaped for $ty {
            fn shape() -> Shape {
                Shape::Named(NamedShape::$shape)
            }
        }
    )*};
}

named!(String: String, str);
named!(Boolean: bool);
named!(Integer: i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);
named!(Float: f32, f64);
named!(Any: Value);

impl<T: Shaped + ?Sized> Shaped for &T {
    fn shape() -> Shape {
        T::shape()
    }
    fn optional() -> bool {
        T::optional()
    }
}

impl<T: Shaped + ?Sized> Shaped for Box<T> {
    fn shape() -> Shape {
        T::shape()
    }
    fn optional() -> bool {
        T::optional()
    }
}

impl<T: Shaped> Shaped for Option<T> {
    fn shape() -> Shape {
        T::shape()
    }
    fn optional() -> bool {
        true
    }
}

impl<T: Shaped> Shaped for Vec<T> {
    fn shape() -> Shape {
        CompoundShape::List(Box::new(T::shape())).into()
    }
}

impl<T: Shaped> Shaped for BTreeMap<String, T> {
    fn shape() -> Shape {
        CompoundShape::Map(Box::new(T::shape())).into()
    }
}

impl<T: Shaped, S> Shaped for HashMap<String, T, S> {
    fn shape() -> Shape {
        CompoundShape::Map(Box::new(T::shape())).into()
    }
}

macro_rules! newtype {
    ($(#[$m:meta])* $name:ident($inner:ty) = $shape:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub $inner);

        impl Shaped for $name {
            fn shape() -> Shape {
                Shape::Named(NamedShape::$shape)
            }
        }

        impl From<$inner> for $name {
            fn from(value: $inner) -> Self {
                Self(value)
            }
        }
    };
}

newtype!(
    /// A file: a path in the writer's stash, or bytes (`file`). Write
    /// one with [`Stash::write`](crate::Stash::write); read one with
    /// [`Stash::read`](crate::Stash::read).
    File(FileContent) = File
);
newtype!(
    /// A safe relative path in the output directory (`output-path`).
    OutputPath(String) = OutputPath
);
newtype!(
    /// A document's source path (`source`).
    Source(String) = Source
);
newtype!(
    /// Where a link goes (`target`): a document and/or anchor, a label,
    /// or an external URL.
    Target(LinkTarget) = Target
);
newtype!(
    /// Inline document-tree content (`inline`).
    Inline(Vec<Node>) = Inline
);
newtype!(
    /// Block document-tree content (`blocks`).
    Blocks(Vec<Node>) = Blocks
);

impl From<&str> for OutputPath {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<&str> for Source {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl Shaped for RenderedPage {
    fn shape() -> Shape {
        pages_shape()
    }
}

impl Shaped for FileEntry {
    fn shape() -> Shape {
        files_shape()
    }
}

//! What renderers of a printed book (LaTeX, PDF) share: the order of its
//! pages ([`outline`]), where its links go ([`link_target`]), code as
//! pieces of one look ([`Code`]), and colors ([`scope_style`],
//! [`admonition_color`]).

mod code;
mod colors;
mod links;
mod outline;

pub use code::{Code, Run};
pub use colors::{Rgb, Style, admonition_color, scope_style};
pub use links::{Target, link_target};
pub use outline::{Entry, NAV_TREE, NavItem, NavTree, Outline, outline};

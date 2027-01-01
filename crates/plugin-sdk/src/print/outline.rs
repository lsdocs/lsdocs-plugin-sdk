//! The pages of a project in the order and depth of a book.

use std::collections::{BTreeMap, HashSet};

use lsdocs_protocol::{CompoundShape, Field, NamedShape, Shape as WireShape};
use serde::{Deserialize, Serialize};

use crate::Shape;
use crate::hooks::Collection;
use crate::shape::Shaped;

/// The navigation tree that transform-nav writes, in the shape it declares.
/// Read it in an `index` hook; it has no entry in a project without
/// transform-nav.
pub const NAV_TREE: Collection<NavTree> = Collection::new("nav-tree");

/// The navigation tree of a project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Shape)]
pub struct NavTree {
    /// The `index` page at the root.
    pub home: Option<NavItem>,
    /// The items after it.
    pub items: Vec<NavItem>,
}

/// An item of the [`NavTree`]: a page, a directory without an `index` page,
/// or a group.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NavItem {
    /// Its title.
    pub title: String,
    /// The page's source path; none for a directory without an `index` page
    /// and for a group.
    pub source: Option<String>,
    /// Whether it is a directory.
    pub section: bool,
    /// The items below it.
    pub children: Vec<NavItem>,
}

/// `NavItem` is recursive, which a derived shape cannot say: its children
/// are declared as a list of any values.
impl Shaped for NavItem {
    fn shape() -> WireShape {
        let any = CompoundShape::List(Box::new(NamedShape::Any.into()));
        let optional = Field::Optional {
            optional: String::shape(),
        };
        CompoundShape::Record(BTreeMap::from([
            ("title".to_owned(), Field::Required(String::shape())),
            ("source".to_owned(), optional),
            ("section".to_owned(), Field::Required(bool::shape())),
            ("children".to_owned(), Field::Required(any.into())),
        ]))
        .into()
    }
}

/// A line of the book's plan. Depth 1 is a chapter, 2 a section of it, and
/// so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A group at the top of the tree: a part of the book.
    Part {
        /// Its title.
        title: String,
    },
    /// What follows is in no part, after one.
    EndPart,
    /// A title without a page: a directory, or a group below the top or in
    /// a part.
    Heading {
        /// Its title.
        title: String,
        /// Its depth; its pages are one deeper.
        depth: u8,
    },
    /// A page. Its first heading has this depth, the others follow on.
    Page {
        /// The document's source path.
        source: String,
        /// Its depth.
        depth: u8,
        /// Its title in the navigation, for a page without a heading.
        title: Option<String>,
    },
}

/// The order of a book.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outline {
    /// The home page, which comes first, as an introduction.
    pub home: Option<String>,
    /// What follows it.
    pub entries: Vec<Entry>,
    /// The pages that the tree does not have. `entries` ends with them.
    pub loose: Vec<String>,
}

/// The order of the documents `sources` in a book: that of the navigation
/// tree, or without one that of their paths, the root's `index` first. Each
/// document is in it once.
pub fn outline(tree: Option<&NavTree>, sources: &[String]) -> Outline {
    let mut rest: Vec<&str> = sources.iter().map(String::as_str).collect();
    rest.sort_unstable();
    rest.dedup();
    let mut out = Walk {
        left: rest.iter().copied().collect(),
        entries: Vec::new(),
    };
    let home = match tree {
        Some(tree) => tree.home.as_ref().and_then(|home| {
            let source = home.source.as_deref()?;
            out.left.remove(source).then(|| source.to_owned())
        }),
        None => rest
            .iter()
            .copied()
            .find(|source| is_root_index(source))
            .filter(|source| out.left.remove(source))
            .map(str::to_owned),
    };
    let mut loose = Vec::new();
    if let Some(tree) = tree {
        if let Some(home) = &tree.home {
            out.items(&home.children, 1, true);
        }
        out.items(&tree.items, 1, true);
        loose = rest
            .iter()
            .filter(|source| out.left.contains(*source))
            .map(|source| (*source).to_owned())
            .collect();
    }
    for source in rest {
        if out.left.remove(source) {
            out.entries.push(Entry::Page {
                source: source.to_owned(),
                depth: 1,
                title: None,
            });
        }
    }
    // A part also ends where the next one starts, and where the book ends.
    let mut entries: Vec<Entry> = Vec::with_capacity(out.entries.len());
    for entry in out.entries {
        if matches!(entry, Entry::Part { .. }) && entries.last() == Some(&Entry::EndPart) {
            entries.pop();
        }
        entries.push(entry);
    }
    if entries.last() == Some(&Entry::EndPart) {
        entries.pop();
    }
    Outline {
        home,
        entries,
        loose,
    }
}

/// Whether `source` is the `index` document at the root, in any markup.
fn is_root_index(source: &str) -> bool {
    !source.contains('/') && source.rsplit_once('.').map_or(source, |(name, _)| name) == "index"
}

struct Walk<'a> {
    /// The documents that have no place yet.
    left: HashSet<&'a str>,
    entries: Vec<Entry>,
}

impl Walk<'_> {
    /// Adds `items` at `depth`; `top`: in no part.
    fn items(&mut self, items: &[NavItem], depth: u8, top: bool) {
        let below = depth.saturating_add(1);
        for item in items {
            if let Some(source) = &item.source {
                let first = self.left.remove(source.as_str());
                if first {
                    self.entries.push(Entry::Page {
                        source: source.clone(),
                        depth,
                        title: Some(item.title.clone()),
                    });
                }
                // What is below a page that has its place elsewhere, or that
                // is not built, takes this one.
                if first {
                    self.items(&item.children, below, false);
                } else {
                    self.items(&item.children, depth, top);
                }
                continue;
            }
            let title = item.title.clone();
            let part = top && !item.section;
            let at = self.entries.len();
            self.items(&item.children, if part { depth } else { below }, false);
            // A title without a page under it says nothing.
            if self.entries.len() > at {
                let entry = if part {
                    Entry::Part { title }
                } else {
                    Entry::Heading { title, depth }
                };
                self.entries.insert(at, entry);
                if part {
                    self.entries.push(Entry::EndPart);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, source: Option<&str>, children: Vec<NavItem>) -> NavItem {
        NavItem {
            title: title.into(),
            source: source.map(Into::into),
            section: false,
            children,
        }
    }

    fn sources(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn page(source: &str, depth: u8, title: Option<&str>) -> Entry {
        Entry::Page {
            source: source.into(),
            depth,
            title: title.map(Into::into),
        }
    }

    #[test]
    fn follows_the_tree() {
        let tree = NavTree {
            home: Some(item("Home", Some("index.md"), vec![])),
            items: vec![
                item(
                    "Guide",
                    Some("guide/index.md"),
                    vec![item("Install", Some("guide/install.md"), vec![])],
                ),
                item("More", None, vec![item("FAQ", Some("faq.md"), vec![])]),
            ],
        };
        let all = sources(&["faq.md", "guide/index.md", "guide/install.md", "index.md"]);
        assert_eq!(
            outline(Some(&tree), &all),
            Outline {
                home: Some("index.md".into()),
                entries: vec![
                    page("guide/index.md", 1, Some("Guide")),
                    page("guide/install.md", 2, Some("Install")),
                    Entry::Part {
                        title: "More".into()
                    },
                    page("faq.md", 1, Some("FAQ")),
                ],
                loose: vec![],
            }
        );
    }

    #[test]
    fn a_part_ends_before_a_page_of_no_part() {
        let part =
            |title: &str, source: &str| item(title, None, vec![item("P", Some(source), vec![])]);
        let tree = NavTree {
            home: None,
            items: vec![
                part("A", "a.md"),
                part("B", "b.md"),
                item("C", Some("c.md"), vec![]),
                part("D", "d.md"),
            ],
        };
        let all = sources(&["a.md", "b.md", "c.md", "d.md"]);
        let title = |t: &str| Entry::Part { title: t.into() };
        assert_eq!(
            outline(Some(&tree), &all).entries,
            [
                title("A"),
                page("a.md", 1, Some("P")),
                title("B"),
                page("b.md", 1, Some("P")),
                Entry::EndPart,
                page("c.md", 1, Some("C")),
                title("D"),
                page("d.md", 1, Some("P")),
            ]
        );
    }

    #[test]
    fn a_group_in_a_part_is_a_chapter_of_it() {
        let inner = item("Inner", None, vec![item("B", Some("b.md"), vec![])]);
        let outer = vec![
            item("A", Some("a.md"), vec![]),
            inner.clone(),
            item("C", Some("c.md"), vec![]),
        ];
        let tree = NavTree {
            home: None,
            items: vec![
                item("Outer", None, outer),
                item("D", Some("d.md"), vec![]),
                item("Last", None, vec![inner]),
            ],
        };
        let all = sources(&["a.md", "b.md", "c.md", "d.md"]);
        assert_eq!(
            outline(Some(&tree), &all).entries,
            [
                Entry::Part {
                    title: "Outer".into()
                },
                page("a.md", 1, Some("A")),
                Entry::Heading {
                    title: "Inner".into(),
                    depth: 1
                },
                page("b.md", 2, Some("B")),
                page("c.md", 1, Some("C")),
                Entry::EndPart,
                page("d.md", 1, Some("D")),
            ]
        );
    }

    #[test]
    fn what_is_below_a_page_that_is_elsewhere() {
        let below = |source: &str| vec![item("Below", Some(source), vec![])];
        let tree = NavTree {
            home: None,
            items: vec![
                item("A", Some("a.md"), below("b.md")),
                item("Again", Some("a.md"), below("c.md")),
                item("Gone", Some("gone.md"), below("d.md")),
            ],
        };
        let all = sources(&["a.md", "b.md", "c.md", "d.md"]);
        assert_eq!(
            outline(Some(&tree), &all).entries,
            [
                page("a.md", 1, Some("A")),
                page("b.md", 2, Some("Below")),
                page("c.md", 1, Some("Below")),
                page("d.md", 1, Some("Below")),
            ]
        );
    }

    #[test]
    fn a_directory_without_a_page_is_a_heading() {
        let directory = NavItem {
            section: true,
            ..item("api", None, vec![item("A", Some("api/a.md"), vec![])])
        };
        let group = item("Group", None, vec![item("C", Some("c.md"), vec![])]);
        let tree = NavTree {
            home: None,
            items: vec![directory, item("B", Some("b.md"), vec![group])],
        };
        let all = sources(&["api/a.md", "b.md", "c.md"]);
        let heading = |title: &str, depth| Entry::Heading {
            title: title.into(),
            depth,
        };
        assert_eq!(
            outline(Some(&tree), &all).entries,
            [
                heading("api", 1),
                page("api/a.md", 2, Some("A")),
                page("b.md", 1, Some("B")),
                heading("Group", 2),
                page("c.md", 3, Some("C")),
            ]
        );
    }

    #[test]
    fn without_a_tree_paths_in_order() {
        let out = outline(None, &sources(&["b.md", "a/z.md", "index.md"]));
        assert_eq!(out.home.as_deref(), Some("index.md"));
        assert_eq!(
            out.entries,
            [page("a/z.md", 1, None), page("b.md", 1, None)]
        );
        assert!(out.loose.is_empty());
        // A translation of the home page is not it.
        let out = outline(None, &sources(&["index.fr.md", "index.md"]));
        assert_eq!(out.home.as_deref(), Some("index.md"));
    }

    #[test]
    fn pages_not_in_the_tree_come_last() {
        let tree = NavTree {
            home: None,
            items: vec![item("Z", Some("z.md"), vec![])],
        };
        let out = outline(Some(&tree), &sources(&["z.md", "b.md", "a.md"]));
        assert_eq!(
            out.entries,
            [
                page("z.md", 1, Some("Z")),
                page("a.md", 1, None),
                page("b.md", 1, None),
            ]
        );
        assert_eq!(out.loose, ["a.md", "b.md"]);
    }

    #[test]
    fn a_page_is_in_the_book_once() {
        let tree = NavTree {
            home: Some(item("Home", Some("index.md"), vec![])),
            items: vec![
                item("A", Some("a.md"), vec![]),
                item("Again", Some("a.md"), vec![]),
                item("Home", Some("index.md"), vec![]),
                item("Gone", Some("gone.md"), vec![]),
                item("Empty", None, vec![item("Gone", Some("gone.md"), vec![])]),
            ],
        };
        let out = outline(Some(&tree), &sources(&["a.md", "index.md"]));
        assert_eq!(out.entries, [page("a.md", 1, Some("A"))]);
        assert!(out.loose.is_empty());
    }
}

//! Where a link of a document goes in a book.

use lsdocs_protocol::SiteInfo;
use lsdocs_protocol::doctree::{Link, LinkTarget};

use crate::html::rewrite_link;
use crate::links::{UrlTarget, resolve_url};

/// Where a link goes, for a reader of the book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// To a place in the book. The renderer knows whether it is there.
    Book {
        /// The document's source path.
        document: String,
        /// The anchor in it; none: its start.
        anchor: Option<String>,
    },
    /// To this address.
    Url(String),
    /// To a file that is not in the book and has no address: only the
    /// link's text is of use.
    Nowhere,
}

/// Where `link` of the document `from` goes: its target if that is
/// resolved, else its URL. A file that is no page goes to where the site
/// has it, if `site` has an absolute `base_url`.
pub fn link_target(from: &str, link: &Link, site: &SiteInfo) -> Target {
    match &link.target {
        Some(LinkTarget { url: Some(url), .. }) => return Target::Url(absolute(url)),
        Some(LinkTarget {
            document,
            anchor,
            label: None,
            url: None,
        }) if document.is_some() || anchor.is_some() => {
            return Target::Book {
                document: document.as_deref().unwrap_or(from).to_owned(),
                anchor: anchor.clone(),
            };
        }
        // No page has this label.
        Some(LinkTarget { label: Some(_), .. }) => return Target::Nowhere,
        _ => {}
    }
    match resolve_url(&link.url, from) {
        UrlTarget::External => Target::Url(absolute(&link.url)),
        UrlTarget::Outside => Target::Nowhere,
        UrlTarget::Internal {
            path: None,
            fragment,
        } => Target::Book {
            document: from.to_owned(),
            anchor: fragment,
        },
        UrlTarget::Internal {
            path: Some(path),
            fragment,
        } => {
            // What is a page on the website is one here.
            if rewrite_link(&link.url) != link.url {
                return Target::Book {
                    document: path,
                    anchor: fragment,
                };
            }
            let base = site.base_url.as_deref().filter(|url| url.contains("://"));
            match base {
                Some(base) => {
                    let mut url = format!("{}/{}", base.trim_end_matches('/'), encode(&path));
                    let address = link.url.split('#').next().unwrap_or_default();
                    if let Some((_, query)) = address.split_once('?') {
                        url.push('?');
                        // It is encoded as far as its author did.
                        url.push_str(&encode(query).replace("%25", "%"));
                    }
                    if let Some(fragment) = fragment {
                        url.push('#');
                        url.push_str(&encode(&fragment));
                    }
                    Target::Url(url)
                }
                None => Target::Nowhere,
            }
        }
    }
}

/// `url` with a scheme: one that starts with `//` has that of the page,
/// which a book does not have.
fn absolute(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_owned()
    }
}

/// `path` as a part of a URL.
fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str) -> Link {
        Link {
            url: url.into(),
            ..Link::default()
        }
    }

    fn site(base_url: &str) -> SiteInfo {
        SiteInfo {
            base_url: Some(base_url.into()),
            ..SiteInfo::default()
        }
    }

    fn book(document: &str, anchor: Option<&str>) -> Target {
        Target::Book {
            document: document.into(),
            anchor: anchor.map(Into::into),
        }
    }

    #[test]
    fn resolved_targets() {
        let to = |document: Option<&str>, anchor: Option<&str>, url: Option<&str>| {
            let link = Link {
                target: Some(LinkTarget {
                    document: document.map(Into::into),
                    anchor: anchor.map(Into::into),
                    label: None,
                    url: url.map(Into::into),
                }),
                ..link("ignored.zip")
            };
            link_target("guide/a.md", &link, &SiteInfo::default())
        };
        assert_eq!(to(Some("b.md"), Some("x"), None), book("b.md", Some("x")));
        assert_eq!(to(Some("b.md"), None, None), book("b.md", None));
        assert_eq!(to(None, Some("x"), None), book("guide/a.md", Some("x")));
        let other = "https://x.y/z.html#f";
        assert_eq!(to(None, None, Some(other)), Target::Url(other.into()));
    }

    #[test]
    fn a_label_that_nothing_has() {
        for url in ["", "my-label"] {
            let link = Link {
                target: Some(LinkTarget {
                    label: Some("my-label".into()),
                    ..LinkTarget::default()
                }),
                ..link(url)
            };
            let to = link_target("guide/a.md", &link, &site("https://e.org"));
            assert_eq!(to, Target::Nowhere);
        }
    }

    #[test]
    fn urls() {
        let to = |url: &str| link_target("guide/a.md", &link(url), &SiteInfo::default());
        for url in ["https://x.y", "mailto:a@b.c"] {
            assert_eq!(to(url), Target::Url(url.into()));
        }
        assert_eq!(to("//x.y"), Target::Url("https://x.y".into()));
        assert_eq!(to("b.md#c"), book("guide/b.md", Some("c")));
        assert_eq!(to("../b%20c.md"), book("b c.md", None));
        assert_eq!(to("/b.md"), book("b.md", None));
        assert_eq!(to("#c"), book("guide/a.md", Some("c")));
        assert_eq!(to("../files/x.zip"), Target::Nowhere);
        assert_eq!(to("../../x.md"), Target::Nowhere);
    }

    #[test]
    fn files_of_the_site() {
        let to = |url: &str, base: &str| link_target("guide/a.md", &link(url), &site(base));
        assert_eq!(
            to("../files/x.zip", "https://e.org/d/"),
            Target::Url("https://e.org/d/files/x.zip".into())
        );
        assert_eq!(
            to("my%20file.pdf#p 2", "https://e.org/d"),
            Target::Url("https://e.org/d/guide/my%20file.pdf#p%202".into())
        );
        assert_eq!(
            to("../s.html?q=a%20b c#x", "https://e.org/d/"),
            Target::Url("https://e.org/d/s.html?q=a%20b%20c#x".into())
        );
        assert_eq!(to("../files/x.zip", "/d/"), Target::Nowhere);
        assert_eq!(to("b.md", "https://e.org/d/"), book("guide/b.md", None));
    }
}

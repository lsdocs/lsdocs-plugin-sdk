//! Helpers for plugins that draw nodes as HTML: escaping, and links as
//! lsdocs writes them, a page of the documentation being the file
//! [`output_path`] names.

use crate::doctree::{Link, LinkTarget};
use crate::relative_path;

/// Escapes text for HTML content and attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Where a document's HTML is written, relative to the output directory:
/// its source path with the extension replaced by `html`.
pub fn output_path(source: &str) -> String {
    match source.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => format!("{stem}.html"),
        _ => format!("{source}.html"),
    }
}

/// The `href` of a link on the page `from`: built from its target if it has
/// a resolved one, else its URL (with links to `.md` files rewritten). It
/// is not escaped.
pub fn link_href(from: &str, link: &Link) -> String {
    match &link.target {
        // An external destination, e.g. from a resolver.
        Some(LinkTarget { url: Some(url), .. }) => url.clone(),
        Some(LinkTarget {
            document,
            anchor,
            label: None,
            url: None,
        }) if document.is_some() || anchor.is_some() => {
            let mut href = match document {
                Some(document) if document != from || anchor.is_none() => {
                    relative_path(from, &output_path(document))
                }
                _ => String::new(),
            };
            if let Some(anchor) = anchor {
                href.push('#');
                href.push_str(anchor);
            }
            href
        }
        _ => rewrite_link(&link.url),
    }
}

/// Rewrites a relative link to a Markdown page so it points at the page's
/// HTML output. Absolute URLs, fragments and other files are unchanged.
pub fn rewrite_link(url: &str) -> String {
    let is_external = url.starts_with("//")
        || url.starts_with('#')
        || url.split_once(':').is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        });
    if is_external {
        return url.to_owned();
    }
    let split = url.find(['#', '?']).unwrap_or(url.len());
    let (path, rest) = url.split_at(split);
    for ext in [".md", ".markdown"] {
        if let Some(stem) = path.strip_suffix(ext)
            && !stem.is_empty()
        {
            return format!("{stem}.html{rest}");
        }
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hrefs() {
        let target = |document: Option<&str>, anchor: Option<&str>| {
            Some(LinkTarget {
                document: document.map(Into::into),
                anchor: anchor.map(Into::into),
                label: None,
                url: None,
            })
        };
        let link = |url: &str, target: Option<LinkTarget>| Link {
            url: url.into(),
            target,
            ..Link::default()
        };
        let from = "guide/a.md";
        assert_eq!(
            link_href(from, &link("x", target(Some("ref/b.rst"), Some("s")))),
            "../ref/b.html#s"
        );
        assert_eq!(link_href(from, &link("x", target(None, Some("s")))), "#s");
        assert_eq!(
            link_href(from, &link("x", target(Some(from), Some("s")))),
            "#s"
        );
        assert_eq!(
            link_href(from, &link("x", target(Some(from), None))),
            "a.html"
        );
        // No target, or an unresolved label: the URL, `.md` rewritten.
        assert_eq!(link_href(from, &link("c.md#t", None)), "c.html#t");
        let label = Some(LinkTarget {
            label: Some("l".into()),
            ..LinkTarget::default()
        });
        assert_eq!(link_href(from, &link("c.md", label)), "c.html");
    }

    #[test]
    fn links_to_pages_are_rewritten() {
        assert_eq!(rewrite_link("guide.md#x"), "guide.html#x");
        assert_eq!(rewrite_link("a.markdown?q"), "a.html?q");
        for url in ["https://x.org/a.md", "//x/a.md", "#a.md", "img.png", ".md"] {
            assert_eq!(rewrite_link(url), url);
        }
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            escape("<a b=\"c\">&'"),
            "&lt;a b=&quot;c&quot;&gt;&amp;&#39;"
        );
    }
}

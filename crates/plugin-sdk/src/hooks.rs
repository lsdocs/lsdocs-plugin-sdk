//! Hook declarations: which node kinds a plugin reads and writes.

use std::fmt;

/// A core node kind of the document tree.
///
/// Declarations name kinds with this instead of strings, so a typo is a
/// compile error. [`Kind::name`] is the `type` string of the kind's nodes
/// (and [`lsdocs_protocol::doctree::Node::kind`]). Plugin-defined
/// (`custom:<kind>`) nodes are not covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// The `section` node.
    Section,
    /// The `heading` node.
    Heading,
    /// The `paragraph` node.
    Paragraph,
    /// The `list` node.
    List,
    /// The `list_item` node.
    ListItem,
    /// The `block_quote` node.
    BlockQuote,
    /// The `code_block` node.
    CodeBlock,
    /// The `table` node.
    Table,
    /// The `table_row` node.
    TableRow,
    /// The `table_cell` node.
    TableCell,
    /// The `thematic_break` node.
    ThematicBreak,
    /// The `raw` node.
    Raw,
    /// The `text` node.
    Text,
    /// The `emphasis` node.
    Emphasis,
    /// The `strong` node.
    Strong,
    /// The `inline_code` node.
    InlineCode,
    /// The `link` node.
    Link,
    /// The `image` node.
    Image,
    /// The `line_break` node.
    LineBreak,
    /// The `admonition` node.
    Admonition,
    /// The `definition_list` node.
    DefinitionList,
    /// The `definition_term` node.
    DefinitionTerm,
    /// The `definition_description` node.
    DefinitionDescription,
    /// The `footnote_reference` node.
    FootnoteReference,
    /// The `footnote_definition` node.
    FootnoteDefinition,
    /// The `math` node.
    Math,
    /// The `figure` node.
    Figure,
    /// The `caption` node.
    Caption,
    /// The `anchor` node.
    Anchor,
    /// The `pending_reference` node.
    PendingReference,
    /// The `object_target` node.
    ObjectTarget,
}

impl Kind {
    /// Every kind, in the order of the document tree's `Node` enum.
    pub const ALL: &'static [Kind] = &[
        Kind::Section,
        Kind::Heading,
        Kind::Paragraph,
        Kind::List,
        Kind::ListItem,
        Kind::BlockQuote,
        Kind::CodeBlock,
        Kind::Table,
        Kind::TableRow,
        Kind::TableCell,
        Kind::ThematicBreak,
        Kind::Raw,
        Kind::Text,
        Kind::Emphasis,
        Kind::Strong,
        Kind::InlineCode,
        Kind::Link,
        Kind::Image,
        Kind::LineBreak,
        Kind::Admonition,
        Kind::DefinitionList,
        Kind::DefinitionTerm,
        Kind::DefinitionDescription,
        Kind::FootnoteReference,
        Kind::FootnoteDefinition,
        Kind::Math,
        Kind::Figure,
        Kind::Caption,
        Kind::Anchor,
        Kind::PendingReference,
        Kind::ObjectTarget,
    ];

    /// The `type` string of this kind's nodes, e.g. `"list_item"`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Section => "section",
            Kind::Heading => "heading",
            Kind::Paragraph => "paragraph",
            Kind::List => "list",
            Kind::ListItem => "list_item",
            Kind::BlockQuote => "block_quote",
            Kind::CodeBlock => "code_block",
            Kind::Table => "table",
            Kind::TableRow => "table_row",
            Kind::TableCell => "table_cell",
            Kind::ThematicBreak => "thematic_break",
            Kind::Raw => "raw",
            Kind::Text => "text",
            Kind::Emphasis => "emphasis",
            Kind::Strong => "strong",
            Kind::InlineCode => "inline_code",
            Kind::Link => "link",
            Kind::Image => "image",
            Kind::LineBreak => "line_break",
            Kind::Admonition => "admonition",
            Kind::DefinitionList => "definition_list",
            Kind::DefinitionTerm => "definition_term",
            Kind::DefinitionDescription => "definition_description",
            Kind::FootnoteReference => "footnote_reference",
            Kind::FootnoteDefinition => "footnote_definition",
            Kind::Math => "math",
            Kind::Figure => "figure",
            Kind::Caption => "caption",
            Kind::Anchor => "anchor",
            Kind::PendingReference => "pending_reference",
            Kind::ObjectTarget => "object_target",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::Kind;
    use lsdocs_doctree::Node;

    /// The `type` const of each variant of `Node`'s schema, minus `custom`
    /// (plugin-defined kinds are not core kinds).
    fn node_type_names() -> Vec<String> {
        let schema = serde_json::to_value(schemars::schema_for!(Node)).unwrap();
        let mut names: Vec<String> = schema["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v["properties"]["type"]["const"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .filter(|n| n != "custom")
            .collect();
        names.sort();
        names
    }

    #[test]
    fn kinds_match_the_doctree_schema() {
        let from_schema = node_type_names();
        assert!(from_schema.len() > 20);
        let mut ours: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
        ours.sort();
        assert_eq!(ours, from_schema);
    }
}

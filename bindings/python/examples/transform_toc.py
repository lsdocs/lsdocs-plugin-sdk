"""A Python port of the first-party ``transform-toc`` plugin.

Collects each document's section tree and writes it to the document's
``toc`` metadata: ``[{id, title, level, children}]``. A first section with a
level 1 heading is the page title and is left out. With the setting
``inline = true`` it also inserts a nested list of links to the sections
into the document's first section, right after its title. Documents with
nothing to list are left alone. The setting ``depth`` (default 3) is the
deepest heading level listed.

Its output must match the Rust plugin exactly; see tests/test_toc_port.py.
"""

from __future__ import annotations

import tomllib
from typing import Any

from lsdocs_plugin import Context, Custom, Metadata, Plugin, Scope, Stage
from lsdocs_plugin import Node as Kind

# Its settings are lsdocs' own plugin's: `.config/lsdocs/<name>/settings.toml`.
SETTINGS = "lsdocs/{name}/settings.toml"
plugin = Plugin("transform-toc-py", "0.1.0", config_files=[SETTINGS])

Node = dict[str, Any]


def plain_text(nodes: list[Node]) -> str:
    out = []
    for node in nodes:
        if node["type"] in ("text", "inline_code"):
            out.append(node["value"])
        elif node["type"] == "image":
            out.append(node.get("alt", ""))
        elif node["type"] != "code_block":
            out.append(plain_text(node.get("children", [])))
    return "".join(out)


def entries(nodes: list[Node], depth: int) -> list[dict[str, Any]]:
    """The sections among ``nodes``, and in custom nodes among them, as
    ``{id, title, children}`` entries, leaving out sections whose title is
    deeper than ``depth``."""
    out = []
    for node in nodes:
        if node["type"] == "custom":
            out.extend(entries(node.get("children", []), depth))
            continue
        if node["type"] != "section" or node.get("id") is None:
            continue
        children = node.get("children", [])
        if not children or children[0]["type"] != "heading":
            continue
        heading = children[0]
        if heading["level"] > depth:
            continue
        out.append(
            {
                "id": node["id"],
                "title": plain_text(heading.get("children", [])),
                "level": heading["level"],
                "children": entries(children[1:], depth),
            }
        )
    return out


def link_list(items: list[dict[str, Any]]) -> Node:
    """A list of links to ``items``, with each item's children nested inside
    it."""
    out = []
    for item in items:
        children: list[Node] = [
            {
                "type": "paragraph",
                "children": [
                    {
                        "type": "link",
                        "url": f"#{item['id']}",
                        "children": [{"type": "text", "value": item["title"]}],
                    }
                ],
            }
        ]
        if item["children"]:
            children.append(link_list(item["children"]))
        out.append({"type": "list_item", "children": children})
    return {"type": "list", "children": out}


# Reads the section tree; writes the `toc` metadata, and with `inline = true`
# the `custom:toc` node inserted into the first section and the list nodes
# inside it (declared either way: it only adds ordering).
@plugin.hook(
    "toc",
    scope=Scope.DOCUMENT,
    stage=Stage.LAYOUT,
    reads=[Kind.SECTION, Kind.HEADING],
    writes=[
        Metadata("toc"),
        Custom("toc"),
        Kind.LIST,
        Kind.LIST_ITEM,
        Kind.PARAGRAPH,
        Kind.LINK,
        Kind.TEXT,
    ],
)
def toc(params: dict[str, Any], ctx: Context) -> Node:
    document: Node = params["document"]
    text = (ctx.settings or {}).get(SETTINGS.format(name=ctx.config["name"]))
    settings = tomllib.loads(text) if text else {}
    sections = entries(document["children"], settings.get("depth", 3))
    if sections:
        rest = sections[1:]
        first = sections[0]
        entries_ = (first["children"] if first["level"] == 1 else [first]) + rest
        if entries_:
            document.setdefault("metadata", {})["toc"] = entries_
        items = first["children"] + rest
        title = next((n for n in document["children"] if n["type"] == "section"), None)
        if settings.get("inline", False) and items and title is not None:
            children = title["children"]
            at = 1 if children and children[0]["type"] == "heading" else 0
            children.insert(at, {"type": "custom", "kind": "toc", "children": [link_list(items)]})
    return document


if __name__ == "__main__":
    plugin.main()

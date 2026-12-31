"""A Python port of the first-party ``transform-toc`` plugin.

Collects each document's section tree and writes it to the document's
``toc`` metadata: ``[{id, title, level, children}]``. A first section with a
level 1 heading is the page title and is left out. A custom node with a
``toc`` attribute (``{title, name, kind}``, the last two optional) and an
anchor as its first child is listed too, wherever it is, as
``{id, title, name, kind, children}``: no ``level``, and ``name`` and
``kind`` only if given. With the setting ``inline = true`` it also inserts a
nested list of links to the sections (never to marked nodes) into the
document's first section, right after its title. Documents with nothing to
list are left alone. The setting ``depth`` (default 3) is the deepest
heading level listed; the marked nodes in a section too deep are listed in
its place.

Its output must match the Rust plugin exactly; see tests/test_toc_port.py and
tests/test_toc_items.py.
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


def entries(nodes: list[Node], depth: int, marked: bool) -> list[dict[str, Any]]:
    """The sections among ``nodes``, and in custom nodes among them, as
    ``{id, title, level, children}`` entries, leaving out sections whose
    title is deeper than ``depth``. With ``marked``, also the custom nodes
    that ask for it, as ``{id, title, name, kind, children}``; those in a
    section that is left out, or in any other node, take its place."""
    out = []
    for node in nodes:
        children = node.get("children", [])
        if node["type"] == "section":
            entry = section_entry(node, depth, marked)
            if entry is not None:
                out.append(entry)
            elif marked:
                out.extend(only_marked(children))
        elif node["type"] == "custom":
            inner = entries(children, depth, marked)
            entry = marked_entry(node) if marked else None
            if entry is not None:
                out.append({**entry, "children": inner})
            else:
                out.extend(inner)
        elif marked:
            out.extend(only_marked(children))
    return out


def only_marked(nodes: list[Node]) -> list[dict[str, Any]]:
    """The entries of the marked nodes among ``nodes``, in what is not
    listed itself: no section there is, as none is shallow enough."""
    return entries(nodes, 0, True)


def section_entry(section: Node, depth: int, marked: bool) -> dict[str, Any] | None:
    """A section's entry, unless its title is deeper than ``depth`` or it
    has no id or title."""
    children = section.get("children", [])
    if section.get("id") is None or not children or children[0]["type"] != "heading":
        return None
    heading = children[0]
    if heading["level"] > depth:
        return None
    return {
        "id": section["id"],
        "title": plain_text(heading.get("children", [])),
        "level": heading["level"],
        "children": entries(children[1:], depth, marked),
    }


def marked_entry(node: Node) -> dict[str, Any] | None:
    """The entry, without its children, of a custom node whose ``toc``
    attribute asks for one: it needs a title, and an anchor as its first
    child. The attribute is another plugin's, so it may be anything."""
    toc = node.get("attrs", {}).get("toc")
    if not isinstance(toc, dict) or not isinstance(toc.get("title"), str):
        return None
    children = node.get("children", [])
    if not children or children[0]["type"] not in ("object_target", "anchor"):
        return None
    entry = {"id": children[0]["id"], "title": toc["title"]}
    for key in ("name", "kind"):
        if isinstance(toc.get(key), str):
            entry[key] = toc[key]
    return entry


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


# Reads the section tree and the anchors of marked nodes (a page of those may
# have no heading); writes the `toc` metadata, and with `inline = true` the
# `custom:toc` node inserted into the first section and the list nodes inside
# it (declared either way: it only adds ordering).
@plugin.hook(
    "toc",
    scope=Scope.DOCUMENT,
    stage=Stage.LAYOUT,
    reads=[Kind.SECTION, Kind.HEADING, Kind.OBJECT_TARGET, Kind.ANCHOR],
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
    depth = settings.get("depth", 3)
    if depth < 0:
        depth = 3
    listed = entries(document["children"], depth, True)
    # The page title (a level 1 first section) is not an entry.
    at = next((i for i, entry in enumerate(listed) if "level" in entry), None)
    if at is not None and listed[at]["level"] == 1:
        listed[at : at + 1] = listed[at]["children"]
    if listed:
        document.setdefault("metadata", {})["toc"] = listed
    # The inline list holds sections only, without the first one, whatever
    # its level is.
    sections = entries(document["children"], depth, False)
    items = sections[0]["children"] + sections[1:] if sections else []
    title = next((n for n in document["children"] if n["type"] == "section"), None)
    if settings.get("inline", False) and items and title is not None:
        children = title.setdefault("children", [])
        at = 1 if children and children[0]["type"] == "heading" else 0
        children.insert(at, {"type": "custom", "kind": "toc", "children": [link_list(items)]})
    return document


if __name__ == "__main__":
    plugin.main()

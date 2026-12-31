"""The Python port of transform-toc lists marked nodes as the Rust one does.

Runs its hook on the cases in tests/toc/items.json (at the repository root),
whose ``toc`` metadata (null for none), and document with ``inline = true``
(``inlined``), are what the Rust plugin makes of them.
"""

import json
from pathlib import Path
from typing import Any

import pytest
import transform_toc
from lsdocs_plugin import testing

ITEMS = Path(__file__).resolve().parents[3] / "tests" / "toc" / "items.json"
CASES = json.loads(ITEMS.read_text(encoding="utf-8"))


def run(case: dict[str, Any], inline: bool) -> dict[str, Any]:
    settings = f"depth = {case['depth']}\ninline = {str(inline).lower()}\n"
    result, _ = testing.hook_document(
        transform_toc.plugin,
        "toc",
        {"source": "a.md", "children": case["children"]},
        settings={"lsdocs/toc/settings.toml": settings},
        config={"dir": ".", "name": "toc"},
    )
    document: dict[str, Any] = result["document"]
    return document


@pytest.mark.parametrize("case", CASES, ids=[case["name"] for case in CASES])
def test_items_are_listed_as_in_rust(case):
    for inline in (False, True):
        document = run(case, inline)
        assert document.get("metadata", {}).get("toc") == case["toc"]
        if inline and "inlined" in case:
            assert document["children"] == case["inlined"]


def test_pages_with_only_anchors_are_read():
    (hook,) = transform_toc.plugin.capabilities["hooks"]
    assert [read["node"] for read in hook["reads"]] == [
        "section",
        "heading",
        "object_target",
        "anchor",
    ]

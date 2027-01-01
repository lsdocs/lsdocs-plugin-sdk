"""The plugin API, exercised in-process through ``lsdocs_plugin.testing``."""

import asyncio
import threading
import time
from typing import Any, cast

import pytest
from lsdocs_plugin import (
    ALL_NODES,
    DOCUMENTS,
    FILES,
    FORMAT,
    PAGES,
    PROTOCOL_VERSION,
    Collection,
    Custom,
    Directive,
    Metadata,
    Node,
    Plugin,
    Priority,
    Role,
    Scope,
    Stage,
    _native,
    testing,
)

# A rewrite hook that may change any node, for tests about handlers.
REWRITE: dict[str, Any] = {"reads": [], "writes": [ALL_NODES]}
COUNTS = Collection("counts", {"record": {"n": "integer"}})


def text(value):
    return {"type": "text", "value": value}


def make_plugin():
    plugin = Plugin("sample", "1.2.3")

    @plugin.parse(extensions=["txt"])
    def parse(params, ctx):
        # Bare document shorthand, without `source`.
        return {"children": [text(line) for line in params["text"].splitlines()]}

    @plugin.hook("count", scope=Scope.DOCUMENT, stage=Stage.DRAFT, reads=[], writes=[COUNTS])
    def count(params, ctx):
        return {"entries": {"counts": [{"n": len(params["document"]["children"])}]}}

    @plugin.hook(
        "shout",
        scope=Scope.DOCUMENT,
        stage=Stage.LAYOUT,
        reads=[Node.TEXT, COUNTS],
        writes=[Node.TEXT],
    )
    def shout(params, ctx):
        ctx.info(f"shouting with {[e['value']['n'] for e in ctx.entries(COUNTS)]!r}")
        doc = params["document"]
        for node in doc["children"]:
            node["value"] = node["value"].upper()
        return {"document": doc, "diagnostics": [{"severity": "hint", "message": "shouted"}]}

    @plugin.render(formats=["txt", "bin"])
    def render(params, ctx):
        joined = "\n".join(n["value"] for n in params["document"]["children"])
        if params["format"]["name"] == "bin":
            return {"output": joined.encode() + b"\x00\xff", "extension": "dat"}
        return f"{ctx.site.get('title')}: {joined}"

    return plugin


def doc(*lines):
    return {"source": "a.txt", "children": [text(line) for line in lines]}


def test_capabilities_follow_the_handlers():
    caps = make_plugin().capabilities
    hooks = caps.pop("hooks")
    assert caps == {
        "parse": {"extensions": ["txt"]},
        "render": {"formats": [{"name": "txt"}, {"name": "bin"}]},
        "max_concurrency": 1,
    }
    assert [(h["id"], h["scope"], h["stage"]) for h in hooks] == [
        ("count", "document", "draft"),
        ("shout", "document", "layout"),
    ]
    assert {"node": "text"} in hooks[1]["reads"]
    assert Plugin("empty").capabilities == {"max_concurrency": 1}


def test_initialize():
    result, _ = testing.call(make_plugin(), "initialize")
    assert result["protocol_version"] == PROTOCOL_VERSION
    assert result["plugin"] == {"name": "sample", "version": "1.2.3"}


def test_parse_shorthand_fills_in_the_document():
    result, events = testing.parse(make_plugin(), "notes/a.txt", "one\ntwo")
    assert result["document"]["source"] == "notes/a.txt"
    assert result["document"]["children"] == [text("one"), text("two")]
    assert events == []


def test_inspect_then_rewrite():
    plugin = make_plugin()
    counted, _ = testing.hook_document(plugin, "count", doc("a", "b"))
    assert counted == {"entries": {"counts": [{"n": 2}]}}

    counts = {"counts": [{"source": "a.txt", "value": {"n": 2}}]}
    result, events = testing.hook_document(plugin, "shout", doc("a", "b"), collections=counts)
    assert [n["value"] for n in result["document"]["children"]] == ["A", "B"]
    assert result["diagnostics"] == [{"severity": "hint", "message": "shouted"}]
    assert events == [{"kind": "log", "level": "info", "message": "shouting with [2]"}]


def test_render_strings_and_bytes():
    plugin = make_plugin()
    result, _ = testing.render(plugin, doc("hi"), "txt", site={"title": "Site"})
    assert result == {"output": b"Site: hi", "extension": "txt"}

    result, _ = testing.render(plugin, doc("hi"), "bin")
    assert result == {"output": b"hi\x00\xff", "extension": "dat"}


def test_project_hook_writes_files_from_pages(tmp_path):
    plugin = make_plugin()

    @plugin.hook("files", scope=Scope.PROJECT, stage=Stage.INDEX, reads=[PAGES], writes=[FILES])
    async def site_files(params, ctx):
        paths = [e["value"]["path"] for e in ctx.entries(PAGES)]
        # File content is bytes, or a file in the stash.
        return {
            "entries": {
                "files": [
                    {
                        "path": "index.txt",
                        "content": ctx.stash.write("lists/index.txt", "\n".join(paths).encode()),
                    },
                    {"path": "raw.bin", "content": {"bytes": b"\x00\xff"}},
                ]
            }
        }

    assert plugin.capabilities["hooks"][-1]["id"] == "files"
    pages = [
        {
            "from": "lsdocs",
            "value": {"source": s, "path": s.replace(".txt", ".html"), "metadata": {}},
        }
        for s in ("a.txt", "b.txt")
    ]
    result, _ = testing.hook_project(
        plugin, "files", collections={"pages": pages}, stash=str(tmp_path)
    )
    assert result == {
        "entries": {
            "files": [
                {"path": "index.txt", "content": {"stash": "lists/index.txt"}},
                {"path": "raw.bin", "content": {"bytes": [0, 255]}},
            ]
        }
    }
    assert (tmp_path / "lists" / "index.txt").read_bytes() == b"a.html\nb.html"


def test_stash_paths_stay_inside(tmp_path):
    plugin = Plugin("p")

    @plugin.hook("t", scope=Scope.PROJECT, stage=Stage.INDEX, reads=[], writes=[])
    def write(params, ctx):
        assert ctx.stash.dir == str(tmp_path)
        assert ctx.stash.read(ctx.stash.write("a.txt", b"x")) == b"x"
        ctx.stash.write("../escape.txt", b"x")

    with pytest.raises(RuntimeError, match="not a relative path inside the stash"):
        testing.hook_project(plugin, "t", stash=str(tmp_path))


def test_collection_round_trip():
    p = Plugin("t", "0.1.0")
    shape = {"record": {"n": "integer"}}

    @p.hook(
        "count",
        scope=Scope.DOCUMENT,
        stage=Stage.EDIT,
        reads=[],
        writes=[{"collection": {"name": "counts", "shape": shape}}],
    )
    def count(params, ctx):
        return {"entries": {"counts": [{"n": len(params["document"]["children"])}]}}

    @p.hook(
        "sum",
        scope=Scope.PROJECT,
        stage=Stage.EDIT,
        reads=[{"collection": {"name": "counts", "shape": shape}}],
        writes=[],
    )
    def total(params, ctx):
        n = sum(e["value"]["n"] for e in ctx.entries("counts"))
        return {"diagnostics": [{"severity": "info", "message": str(n)}]}

    a = {"source": "a.md", "children": [text("x"), text("y")]}
    b = {"source": "b.md", "children": [text("x"), text("y"), text("z")]}
    run = testing.run(p, [a, b])
    assert run.diagnostics[-1]["message"] == "5"
    assert run.entries("counts")[1] == {"from": "t", "source": "b.md", "value": {"n": 3}}
    assert [d["source"] for d in run.documents] == ["a.md", "b.md"]


def test_missing_writes_is_an_error():
    plugin = Plugin("p")
    with pytest.raises(ValueError, match="hook `toc` must declare `writes`"):
        plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[Node.HEADING])
    with pytest.raises(ValueError, match="hook `toc` must declare `reads`"):
        plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, writes=[])


def test_is_unread_is_false_until_initialized():
    plugin = Plugin("p")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[], writes=[COUNTS])
    def count(params, ctx):
        assert ctx.is_unread(COUNTS) is False
        assert ctx.is_unread("counts") is False
        return None

    testing.hook_document(plugin, "t", doc())


def test_renderers_read_and_write_collections():
    plugin = Plugin("r")
    words = Collection("words", "integer")

    @plugin.render(formats=["txt"], reads=[PAGES], writes=[words])
    def render(params, ctx):
        n = len(ctx.entries(PAGES))
        return {"output": f"{n} pages", "entries": {"words": [n]}}

    caps = plugin.capabilities["render"]
    assert caps["reads"] == [PAGES._data]
    assert caps["writes"] == [words._data]
    result, _ = testing.render(plugin, doc(), "txt", collections={"pages": []})
    assert result == {"output": b"0 pages", "extension": "txt", "entries": {"words": [0]}}
    with pytest.raises(ValueError, match="collection"):
        plugin.render(formats=["txt"], reads=[Node.TEXT])(render)


def test_parsers_declare_builtins():
    plugin = Plugin("rst")

    @plugin.parse(
        extensions=["rst"],
        directives=[{"name": "note", "content": "blocks"}],
        roles=[{"name": "ref"}],
    )
    def parse(params, ctx):
        return {"children": []}

    assert plugin.capabilities["parse"]["builtins"] == {
        "directives": [{"name": "note", "content": "blocks"}],
        "roles": [{"name": "ref"}],
    }


def test_context_settings_progress_and_diagnostics():
    plugin = Plugin("ctx")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        ctx.progress("halfway", 50)
        ctx.diagnostic({"severity": "warning", "message": "careful", "code": "x"})
        ctx.log("debug", f"depth={ctx.settings['depth']} name={ctx.config['name']}")
        return params["document"]

    _, events = testing.hook_document(
        plugin, "t", doc(), settings={"depth": 2}, config={"dir": "/c", "name": "t"}
    )
    assert events == [
        {"kind": "progress", "message": "halfway", "percentage": 50},
        {
            "kind": "diagnostics",
            "diagnostics": [{"severity": "warning", "message": "careful", "code": "x"}],
        },
        {"kind": "log", "level": "debug", "message": "depth=2 name=t"},
    ]


def test_exceptions_carry_their_traceback():
    plugin = Plugin("broken")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        raise ValueError("no good")

    with pytest.raises(RuntimeError) as err:
        testing.hook_document(plugin, "t", doc())
    message = str(err.value)
    assert message.startswith("ValueError: no good")
    assert "Traceback (most recent call last):" in message
    assert "in apply" in message


def test_invalid_results_are_reported():
    plugin = Plugin("bad")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        return {"document": "not a document"}

    with pytest.raises(RuntimeError, match="hook `t` returned an invalid document"):
        testing.hook_document(plugin, "t", doc())


def test_unsupported_values_are_rejected():
    plugin = Plugin("bad")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        return {"document": object()}

    with pytest.raises(RuntimeError, match="cannot send a value of type object"):
        testing.hook_document(plugin, "t", doc())


def test_old_stage_names_are_refused():
    plugin = Plugin("old")
    with pytest.raises(ValueError, match="structure"):

        @plugin.hook("t", scope=Scope.DOCUMENT, stage=cast(Any, "structure"), **REWRITE)
        def apply(params, ctx):
            return {}


def test_bad_log_level():
    plugin = Plugin("bad")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        ctx.log("loud", "x")

    with pytest.raises(RuntimeError, match='unknown log level "loud"'):
        testing.hook_document(plugin, "t", doc())


# --- async def handlers ----------------------------------------------------


def test_async_handlers_in_every_phase():
    plugin = Plugin("async")

    @plugin.parse(extensions=["txt"])
    async def parse(params, ctx):
        await asyncio.sleep(0)
        return {"children": [text(params["text"])]}

    @plugin.hook("count", scope=Scope.DOCUMENT, stage=Stage.DRAFT, reads=[], writes=[Metadata("n")])
    async def count(params, ctx):
        await asyncio.sleep(0)
        return {"metadata": {"n": "counted"}}

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    async def apply(params, ctx):
        await asyncio.sleep(0.01)
        ctx.info("from a coroutine")
        return params["document"]

    @plugin.render(formats=["txt"])
    async def render(params, ctx):
        return "rendered"

    assert testing.parse(plugin, "a.txt", "hi")[0]["document"]["children"] == [text("hi")]
    assert testing.hook_document(plugin, "count", doc())[0] == {"metadata": {"n": "counted"}}
    result, events = testing.hook_document(plugin, "t", doc("x"))
    assert result["document"]["children"] == [text("x")]
    assert events == [{"kind": "log", "level": "info", "message": "from a coroutine"}]
    assert testing.render(plugin, doc(), "txt")[0]["output"] == b"rendered"


def test_one_loop_is_shared_across_calls():
    plugin = Plugin("loop")
    loops = []
    state: dict[str, Any] = {}

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    async def apply(params, ctx):
        loops.append(asyncio.get_running_loop())
        # A loop-bound object created in one call must work in the next.
        lock = state.setdefault("lock", asyncio.Lock())
        async with lock:
            pass
        return params["document"]

    testing.hook_document(plugin, "t", doc())
    testing.hook_document(plugin, "t", doc())
    assert len(loops) == 2 and loops[0] is loops[1]


def test_sync_handlers_returning_awaitables_are_awaited():
    plugin = Plugin("awaitable")

    async def later(document):
        return document

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    def apply(params, ctx):
        return later(params["document"])

    assert testing.hook_document(plugin, "t", doc("y"))[0]["document"]["children"] == [text("y")]


def test_async_exceptions_carry_their_traceback():
    plugin = Plugin("broken-async")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    async def apply(params, ctx):
        await asyncio.sleep(0)
        raise KeyError("missing")

    with pytest.raises(RuntimeError) as err:
        testing.hook_document(plugin, "t", doc())
    message = str(err.value)
    assert message.startswith("KeyError: 'missing'")
    assert "in apply" in message


def test_async_calls_overlap_and_release_the_gil():
    plugin = Plugin("overlap", max_concurrency=2)

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, **REWRITE)
    async def apply(params, ctx):
        await asyncio.sleep(0.3)
        return params["document"]

    results = []
    threads = [
        threading.Thread(target=lambda: results.append(testing.hook_document(plugin, "t", doc())))
        for _ in range(2)
    ]
    start = time.perf_counter()
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    elapsed = time.perf_counter() - start
    assert len(results) == 2
    assert elapsed < 0.55, f"two 0.3 s handlers took {elapsed:.2f} s; they did not overlap"


def test_config_files_are_read_at_initialize(tmp_path):
    settings = tmp_path / "acme" / "t" / "settings.toml"
    settings.parent.mkdir(parents=True)
    settings.write_bytes(b"depth = 4\n")
    plugin = Plugin("cfg", "1.0", config_files=["acme/{name}/settings.toml", "acme/{name}/x.ini"])

    @plugin.hook(
        "t", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[Node.TEXT], writes=[Node.TEXT]
    )
    def apply(params, ctx):
        ctx.info(repr(ctx.settings))
        return params["document"]

    config = {"dir": str(tmp_path), "name": "t"}
    result, _ = testing.call(plugin, "initialize", {}, config=config)
    assert result["config_files"] == ["acme/t/settings.toml", "acme/t/x.ini"]
    _, events = testing.hook_document(plugin, "t", doc(), config=config)
    assert events[0]["message"] == repr(
        {"acme/t/settings.toml": "depth = 4\n", "acme/t/x.ini": None}
    )


# -- hooks --------------------------------------------------------------------


def test_hook_declaration_is_sent():
    plugin = Plugin("p", "0.1.0")

    @plugin.hook(
        "toc",
        scope=Scope.DOCUMENT,
        stage=Stage.LAYOUT,
        reads=[Node.SECTION, Node.HEADING],
        writes=[Metadata("toc")],
    )
    def toc(params, ctx):
        return {"metadata": {"toc": []}}

    assert plugin.capabilities["hooks"] == [
        {
            "id": "toc",
            "scope": "document",
            "stage": "layout",
            "reads": [{"node": "section"}, {"node": "heading"}],
            "writes": [{"metadata": "toc"}],
        }
    ]


def test_every_kind_of_data_and_ordering_is_declared():
    plugin = Plugin("p")

    @plugin.hook(
        "all",
        scope=Scope.PROJECT,
        stage=Stage.INDEX,
        reads=[Custom("mermaid"), Directive("note"), Role("py:*"), PAGES, {"node": "*"}],
        writes=[DOCUMENTS],
        priority=Priority.LATE,
    )
    def run(params, ctx):
        return None

    @plugin.hook("open", scope=Scope.DOCUMENT, stage=Stage.DRAFT, reads=[], writes=[])
    def open_(params, ctx):
        return None

    all_, open_decl = plugin.capabilities["hooks"]
    assert all_ == {
        "id": "all",
        "scope": "project",
        "stage": "index",
        "reads": [
            {"node": "custom:mermaid"},
            {"directive": "note"},
            {"role": "py:*"},
            PAGES._data,
            {"node": "*"},
        ],
        "writes": [{"documents": {}}],
        "priority": 700,
    }
    # Empty lists: it reads and writes nothing.
    assert open_decl == {
        "id": "open",
        "scope": "document",
        "stage": "draft",
        "reads": [],
        "writes": [],
    }


def test_priority_and_the_generate_stage():
    plugin = Plugin("p")

    @plugin.hook(
        "g",
        scope=Scope.PROJECT,
        stage=Stage.GENERATE,
        priority=Priority.EARLY,
        reads=[],
        writes=[DOCUMENTS],
    )
    def run(params, ctx):
        return None

    (decl,) = plugin.capabilities["hooks"]
    assert (decl["stage"], decl["priority"]) == ("generate", 300)
    assert [p.value for p in Priority] == [100, 300, 500, 700, 900]
    assert [p.name for p in Priority] == ["FIRST", "EARLY", "NORMAL", "LATE", "LAST"]


def test_documents_are_write_only():
    with pytest.raises(ValueError, match="documents is write-only"):
        Plugin("p").hook("d", scope=Scope.DOCUMENT, stage=Stage.DRAFT, reads=[DOCUMENTS], writes=[])


def test_nodes_are_the_core_kinds():
    assert [kind.value for kind in Node] == _native.NODE_KINDS
    assert all(kind.name == kind.value.upper() for kind in Node)


def test_after_is_gone():
    with pytest.raises(TypeError):
        old: dict[str, Any] = {"after": ["x/y"]}
        Plugin("p").hook("d", scope=Scope.DOCUMENT, stage=Stage.DRAFT, reads=[], writes=[], **old)


def test_node_kinds_come_from_the_sdk():
    assert Node.SECTION.value == "section"
    assert Node.LIST_ITEM.value == "list_item"
    assert Node.OBJECT_TARGET.value == "object_target"


def test_bad_names_are_value_errors():
    bad_items = (
        lambda: Metadata(""),
        lambda: Collection("a b"),
        lambda: Custom(""),
        lambda: Role("py*"),
        lambda: Directive(""),
    )
    for bad in bad_items:
        with pytest.raises(ValueError):
            bad()


def test_reads_must_be_data():
    plugin = Plugin("p")
    with pytest.raises(TypeError):
        plugin.hook("x", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=["heading"], writes=[])


def test_inspect_hook_returns_metadata_and_entries():
    plugin = Plugin("p")

    @plugin.hook(
        "toc",
        scope=Scope.DOCUMENT,
        stage=Stage.LAYOUT,
        reads=[],
        writes=[Metadata("toc"), Metadata("old"), Collection("headings", "integer")],
    )
    def toc(params, ctx):
        assert params["hook"] == "toc"
        n = len(params["document"]["children"])
        return {
            "metadata": {"toc": [n], "old": None},
            "entries": {"headings": [n]},
            "dependencies": ["x.txt"],
        }

    # No node kind written, so it is an inspect hook.
    result, _ = testing.hook_document(plugin, "toc", doc("a", "b"))
    assert result["metadata"] == {"toc": [2], "old": None}
    assert result["entries"] == {"headings": [2]}
    assert result["dependencies"] == ["x.txt"]
    assert "document" not in result


def test_inspect_hook_cannot_return_a_document():
    plugin = Plugin("p")

    @plugin.hook(
        "toc", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[], writes=[Metadata("toc")]
    )
    def toc(params, ctx):
        return params["document"]

    with pytest.raises(RuntimeError, match=r"toc.*cannot return a document"):
        testing.hook_document(plugin, "toc", doc("a"))


def test_undeclared_writes_are_errors():
    plugin = Plugin("p")

    @plugin.hook(
        "toc", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[], writes=[Metadata("toc")]
    )
    def toc(params, ctx):
        return {"metadata": {"other": 1}}

    with pytest.raises(RuntimeError, match="other"):
        testing.hook_document(plugin, "toc", doc("a"))

    @plugin.hook("more", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[], writes=[])
    def more(params, ctx):
        return {"entries": {"undeclared": [1]}}

    with pytest.raises(RuntimeError, match="undeclared"):
        testing.hook_document(plugin, "more", doc("a"))


def test_rewrite_hook_returns_the_document():
    plugin = Plugin("p")

    @plugin.hook(
        "shout", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[Node.TEXT], writes=[Node.TEXT]
    )
    def shout(params, ctx):
        document = params["document"]
        for node in document["children"]:
            node["value"] = node["value"].upper()
        return document

    result, _ = testing.hook_document(plugin, "shout", doc("a"))
    assert result["document"]["children"] == [text("A")]


def test_project_hook_reads_entries_through_the_context():
    plugin = Plugin("p")
    headings = Collection("headings", "integer")

    @plugin.hook(
        "tree",
        scope=Scope.PROJECT,
        stage=Stage.EDIT,
        reads=[headings],
        writes=[Collection("tree", {"list": "string"})],
    )
    def tree(params, ctx):
        assert params == {"hook": "tree"}
        return {"entries": {"tree": [sorted(e["source"] for e in ctx.entries(headings))]}}

    delivered = {"headings": [{"source": "b.txt", "value": 1}, {"source": "a.txt", "value": 2}]}
    result, _ = testing.hook_project(plugin, "tree", collections=delivered)
    assert result["entries"] == {"tree": [["a.txt", "b.txt"]]}


def test_reading_an_undeclared_collection_fails():
    plugin = Plugin("p")

    @plugin.hook("tree", scope=Scope.PROJECT, stage=Stage.EDIT, reads=[], writes=[])
    def tree(params, ctx):
        ctx.entries("headings")

    with pytest.raises(RuntimeError, match="headings"):
        testing.hook_project(plugin, "tree", collections={"headings": []})


def test_async_hooks_run():
    plugin = Plugin("p")

    @plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.LAYOUT, reads=[], writes=[Metadata("n")])
    async def toc(params, ctx):
        await asyncio.sleep(0)
        return {"metadata": {"n": 1}}

    assert testing.hook_document(plugin, "toc", doc())[0]["metadata"] == {"n": 1}


def test_defines_are_declared_per_session():
    plugin = Plugin("p")
    plugin.defines(nodes=["custom:note", {"name": "custom:x", "override": True}])
    defines = testing.call(plugin, "initialize", {"protocol_version": PROTOCOL_VERSION})[0][
        "capabilities"
    ]["defines"]
    assert defines == {"nodes": [{"name": "custom:note"}, {"name": "custom:x", "override": True}]}


def test_declared_descriptions_reach_the_host():
    plugin = Plugin("p")
    plugin.defines(
        directives=[
            {
                "name": "aside",
                "description": "A side note.",
                "options": {
                    "class": "value",
                    "hidden": {"kind": "flag", "description": "Leave it out."},
                },
            }
        ],
        roles=[{"name": "kbd", "description": "A key."}],
    )
    defines = testing.call(plugin, "initialize", {"protocol_version": PROTOCOL_VERSION})[0][
        "capabilities"
    ]["defines"]
    assert defines["directives"] == [
        {
            "name": "aside",
            "description": "A side note.",
            "options": {
                "class": "value",
                "hidden": {"kind": "flag", "description": "Leave it out."},
            },
        }
    ]
    assert defines["roles"] == [{"name": "kbd", "description": "A key."}]


PDF = {"name": "pdf", "markup": "typst"}


def test_collections_are_kept_by_format():
    plugin = Plugin("x")
    nav = Collection("nav", "string")

    @plugin.hook(
        "read",
        scope=Scope.PROJECT,
        stage=Stage.INDEX,
        reads=[nav, FORMAT],
        writes=[],
        formats=["pdf"],
    )
    def read(params, ctx):
        values = [e["value"] for e in ctx.entries(nav)]
        return {"diagnostics": [{"severity": "info", "message": f"{ctx.format['name']} {values}"}]}

    assert plugin.capabilities["hooks"][0]["formats"] == ["pdf"]
    for format, name in [(PDF, "pdf"), ("html", "html")]:
        result, _ = testing.call(
            plugin,
            "hook/project",
            {"hook": "read", "format": format},
            collections={"nav": [{"value": name}]},
        )
        assert result["diagnostics"][0]["message"] == f"{name} ['{name}']"


def test_format_needs_a_declaration():
    plugin = Plugin("x")

    @plugin.hook("ask", scope=Scope.PROJECT, stage=Stage.INDEX, reads=[], writes=[])
    def ask(params, ctx):
        return {"diagnostics": [{"severity": "info", "message": ctx.format["name"]}]}

    with pytest.raises(RuntimeError, match="FORMAT"):
        testing.hook_project(plugin, "ask")


def test_plugins_draw_their_nodes():
    plugin = Plugin("x")
    plugin.defines(nodes=["custom:button"])

    @plugin.draw("button", markups=["html", "typst"])
    def button(params, ctx):
        assert ctx.format == params["format"]
        if params["format"]["markup"] == "typst":
            return None
        return {
            "nodes": ["<b>", *params["node"]["children"], "</b>"],
            "files": [{"path": "b.svg", "content": {"bytes": b"x"}}],
        }

    link = {"type": "link", "url": "a.md", "children": [{"type": "text", "value": "Go"}]}
    node = {"type": "custom", "kind": "button", "children": [link]}
    result, _ = testing.draw(plugin, [node])
    raw = [{"type": "raw", "format": "html", "value": v} for v in ("<b>", "</b>")]
    assert result["drawn"] == [[raw[0], link, raw[1]]]
    assert result["files"][0]["path"] == "b.svg"
    assert testing.draw(plugin, [node], PDF)[0]["drawn"] == [None]


def test_renderers_give_their_formats():
    plugin = Plugin("x")

    @plugin.render(formats=["txt", {**PDF, "separate": True, "pages": False}], draws=["custom:x"])
    def render(params, ctx):
        assert ctx.format == params["format"]
        return f"{ctx.format['markup']} {ctx.drawn_files}"

    assert plugin.capabilities["render"]["formats"][1]["pages"] is False
    assert testing.render(plugin, doc(), PDF)[0]["output"] == b"typst []"
    with pytest.raises(ValueError, match="format"):
        plugin.render(formats=[{"markup": "x"}])(render)

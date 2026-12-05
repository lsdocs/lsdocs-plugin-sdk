"""The plugin API, exercised in-process through ``lsdocs_plugin.testing``."""

import asyncio
import threading
import time

import pytest

from lsdocs_plugin import (
    ANY,
    DOCUMENTS,
    PROTOCOL_VERSION,
    Custom,
    Export,
    Metadata,
    Node,
    Plugin,
    Scope,
    Stage,
    testing,
)


def text(value):
    return {"type": "text", "value": value}


def make_plugin():
    plugin = Plugin("sample", "1.2.3")

    @plugin.parse(extensions=["txt"])
    def parse(params, ctx):
        # Bare document shorthand, without `source`.
        return {"children": [text(line) for line in params["text"].splitlines()]}

    @plugin.hook("count", scope=Scope.DOCUMENT, stage=Stage.STRUCTURE, writes=[Export("counts")])
    def count(params, ctx):
        return {"exports": {"counts": len(params["document"]["children"])}}

    @plugin.hook(
        "shout",
        scope=Scope.DOCUMENT,
        stage=Stage.DECORATE,
        reads=[Node.TEXT, Export("counts")],
        writes=[Node.TEXT],
    )
    def shout(params, ctx):
        ctx.info(f"shouting with {ctx.export(Export('counts'))!r}")
        doc = params["document"]
        for node in doc["children"]:
            node["value"] = node["value"].upper()
        return {"document": doc, "diagnostics": [{"severity": "hint", "message": "shouted"}]}

    @plugin.render(formats=["txt", "bin"])
    def render(params, ctx):
        joined = "\n".join(n["value"] for n in params["document"]["children"])
        if params["format"] == "bin":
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
        "render": {"formats": ["txt", "bin"]},
        "max_concurrency": 1,
    }
    assert [(h["id"], h["scope"], h["stage"]) for h in hooks] == [
        ("count", "document", "structure"),
        ("shout", "document", "decorate"),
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
    assert counted == {"exports": {"counts": 2}}

    result, events = testing.hook_document(plugin, "shout", doc("a", "b"), exports={"counts": {"a.txt": 2}})
    assert [n["value"] for n in result["document"]["children"]] == ["A", "B"]
    assert result["diagnostics"] == [{"severity": "hint", "message": "shouted"}]
    assert events == [{"kind": "log", "level": "info", "message": "shouting with {'a.txt': 2}"}]


def test_render_strings_and_bytes():
    plugin = make_plugin()
    result, _ = testing.render(plugin, doc("hi"), "txt", site={"title": "Site"})
    assert result == {"output": b"Site: hi", "extension": "txt"}

    result, _ = testing.render(plugin, doc("hi"), "bin")
    assert result == {"output": b"hi\x00\xff", "extension": "dat"}


def test_project_hook_returns_extra_files():
    plugin = make_plugin()

    @plugin.hook("files", scope=Scope.PROJECT, stage=Stage.ASSEMBLE, reads=[Export("pages")], writes=[])
    async def site_files(params, ctx):
        paths = [page["path"] for page in ctx.export(Export("pages"))]
        # Outputs may be str or bytes.
        return {
            "files": [
                {"path": "index.txt", "output": "\n".join(paths)},
                {"path": "raw.bin", "output": b"\x00\xff"},
            ]
        }

    assert plugin.capabilities["hooks"][-1]["id"] == "files"
    pages = [{"source": "a.txt", "path": "a.txt"}, {"source": "b.txt", "path": "b.txt"}]
    result, _ = testing.hook_project(plugin, "files", exports={"pages": pages})
    assert result == {
        "files": [
            {"path": "index.txt", "output": b"a.txt\nb.txt"},
            {"path": "raw.bin", "output": b"\x00\xff"},
        ]
    }


def test_context_settings_progress_and_diagnostics():
    plugin = Plugin("ctx")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
    def apply(params, ctx):
        ctx.progress("halfway", 50)
        ctx.diagnostic({"severity": "warning", "message": "careful", "code": "x"})
        ctx.log("debug", f"depth={ctx.settings['depth']} name={ctx.config['name']}")
        return params["document"]

    _, events = testing.hook_document(plugin, "t", doc(), settings={"depth": 2}, config={"dir": "/c", "name": "t"})
    assert events == [
        {"kind": "progress", "message": "halfway", "percentage": 50},
        {"kind": "diagnostics", "diagnostics": [{"severity": "warning", "message": "careful", "code": "x"}]},
        {"kind": "log", "level": "debug", "message": "depth=2 name=t"},
    ]


def test_exceptions_carry_their_traceback():
    plugin = Plugin("broken")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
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

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
    def apply(params, ctx):
        return {"document": "not a document"}

    with pytest.raises(RuntimeError, match="hook `t` returned an invalid document"):
        testing.hook_document(plugin, "t", doc())


def test_unsupported_values_are_rejected():
    plugin = Plugin("bad")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
    def apply(params, ctx):
        return {"document": object()}

    with pytest.raises(RuntimeError, match="cannot send a value of type object"):
        testing.hook_document(plugin, "t", doc())


def test_bad_log_level():
    plugin = Plugin("bad")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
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

    @plugin.hook("count", scope=Scope.DOCUMENT, stage=Stage.STRUCTURE, writes=[Metadata("n")])
    async def count(params, ctx):
        await asyncio.sleep(0)
        return {"metadata": {"n": "counted"}}

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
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
    state = {}

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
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

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
    def apply(params, ctx):
        return later(params["document"])

    assert testing.hook_document(plugin, "t", doc("y"))[0]["document"]["children"] == [text("y")]


def test_async_exceptions_carry_their_traceback():
    plugin = Plugin("broken-async")

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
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

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE)
    async def apply(params, ctx):
        await asyncio.sleep(0.3)
        return params["document"]

    results = []
    threads = [threading.Thread(target=lambda: results.append(testing.hook_document(plugin, "t", doc()))) for _ in range(2)]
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

    @plugin.hook("t", scope=Scope.DOCUMENT, stage=Stage.DECORATE, reads=[Node.TEXT], writes=[Node.TEXT])
    def apply(params, ctx):
        ctx.info(repr(ctx.settings))
        return params["document"]

    config = {"dir": str(tmp_path), "name": "t"}
    result, _ = testing.call(plugin, "initialize", {}, config=config)
    assert result["config_files"] == ["acme/t/settings.toml", "acme/t/x.ini"]
    _, events = testing.hook_document(plugin, "t", doc(), config=config)
    assert events[0]["message"] == repr({"acme/t/settings.toml": "depth = 4\n", "acme/t/x.ini": None})


# -- hooks --------------------------------------------------------------------


def test_hook_declaration_is_sent():
    plugin = Plugin("p", "0.1.0")

    @plugin.hook(
        "toc",
        scope=Scope.DOCUMENT,
        stage=Stage.DECORATE,
        reads=[Node.SECTION, Node.HEADING],
        writes=[Metadata("toc")],
    )
    def toc(params, ctx):
        return {"metadata": {"toc": []}}

    assert plugin.capabilities["hooks"] == [
        {
            "id": "toc",
            "scope": "document",
            "stage": "decorate",
            "reads": [{"node": "section"}, {"node": "heading"}],
            "writes": [{"metadata": "toc"}],
        }
    ]


def test_every_kind_of_data_and_ordering_is_declared():
    plugin = Plugin("p")

    @plugin.hook(
        "all",
        scope=Scope.PROJECT,
        stage=Stage.ASSEMBLE,
        reads=[Custom("mermaid"), Export("pages"), ANY],
        writes=[DOCUMENTS],
        before=["q/*"],
        after=["q/x"],
    )
    def run(params, ctx):
        return None

    @plugin.hook("open", scope=Scope.DOCUMENT, stage=Stage.STRUCTURE)
    def open_(params, ctx):
        return None

    all_, open_decl = plugin.capabilities["hooks"]
    assert all_ == {
        "id": "all",
        "scope": "project",
        "stage": "assemble",
        "reads": [{"node": "custom:mermaid"}, {"export": "pages"}, {"any": {}}],
        "writes": [{"documents": {}}],
        "before": ["q/*"],
        "after": ["q/x"],
    }
    # Left out: reads and writes mean anything.
    assert open_decl == {"id": "open", "scope": "document", "stage": "structure"}


def test_node_kinds_come_from_the_sdk():
    assert Node.SECTION.value == "section"
    assert Node.LIST_ITEM.value == "list_item"
    assert Node.OBJECT_TARGET.value == "object_target"


def test_bad_names_are_value_errors():
    for bad in (lambda: Metadata(""), lambda: Export("a b"), lambda: Custom("")):
        with pytest.raises(ValueError):
            bad()


def test_reads_must_be_data():
    plugin = Plugin("p")
    with pytest.raises(TypeError):
        plugin.hook("x", scope=Scope.DOCUMENT, stage=Stage.DECORATE, reads=["heading"])


def test_inspect_hook_returns_metadata_and_exports():
    plugin = Plugin("p")

    @plugin.hook(
        "toc",
        scope=Scope.DOCUMENT,
        stage=Stage.DECORATE,
        writes=[Metadata("toc"), Metadata("old"), Export("headings")],
    )
    def toc(params, ctx):
        assert params["hook"] == "toc"
        n = len(params["document"]["children"])
        return {
            "metadata": {"toc": [n], "old": None},
            "exports": {"headings": n},
            "dependencies": ["x.txt"],
        }

    # No node kind written, so it is an inspect hook.
    result, _ = testing.hook_document(plugin, "toc", doc("a", "b"))
    assert result["metadata"] == {"toc": [2], "old": None}
    assert result["exports"] == {"headings": 2}
    assert result["dependencies"] == ["x.txt"]
    assert "document" not in result


def test_inspect_hook_cannot_return_a_document():
    plugin = Plugin("p")

    @plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.DECORATE, writes=[Metadata("toc")])
    def toc(params, ctx):
        return params["document"]

    with pytest.raises(RuntimeError, match="toc.*cannot return a document"):
        testing.hook_document(plugin, "toc", doc("a"))


def test_undeclared_writes_are_errors():
    plugin = Plugin("p")

    @plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.DECORATE, writes=[Metadata("toc")])
    def toc(params, ctx):
        return {"metadata": {"other": 1}}

    with pytest.raises(RuntimeError, match="other"):
        testing.hook_document(plugin, "toc", doc("a"))


def test_rewrite_hook_returns_the_document():
    plugin = Plugin("p")

    @plugin.hook("shout", scope=Scope.DOCUMENT, stage=Stage.DECORATE, writes=[Node.TEXT])
    def shout(params, ctx):
        document = params["document"]
        for node in document["children"]:
            node["value"] = node["value"].upper()
        return document

    result, _ = testing.hook_document(plugin, "shout", doc("a"))
    assert result["document"]["children"] == [text("A")]


def test_project_hook_reads_exports_through_the_context():
    plugin = Plugin("p")

    @plugin.hook(
        "tree",
        scope=Scope.PROJECT,
        stage=Stage.RESOLVE,
        reads=[Export("headings")],
        writes=[Export("tree")],
    )
    def tree(params, ctx):
        assert params == {"hook": "tree"}
        headings = ctx.export(Export("headings"))
        return {"exports": {"tree": sorted(headings)}}

    result, _ = testing.hook_project(plugin, "tree", exports={"headings": {"b.txt": 1, "a.txt": 2}})
    assert result["exports"] == {"tree": ["a.txt", "b.txt"]}


def test_reading_an_undeclared_export_fails():
    plugin = Plugin("p")

    @plugin.hook("tree", scope=Scope.PROJECT, stage=Stage.RESOLVE, writes=[])
    def tree(params, ctx):
        ctx.export(Export("headings"))

    with pytest.raises(RuntimeError, match="headings"):
        testing.hook_project(plugin, "tree", exports={"headings": {}})


def test_async_hooks_run():
    plugin = Plugin("p")

    @plugin.hook("toc", scope=Scope.DOCUMENT, stage=Stage.DECORATE, writes=[Metadata("n")])
    async def toc(params, ctx):
        await asyncio.sleep(0)
        return {"metadata": {"n": 1}}

    assert testing.hook_document(plugin, "toc", doc())[0]["metadata"] == {"n": 1}


def test_defines_are_declared_per_session():
    plugin = Plugin("p")
    plugin.defines(nodes=["custom:note", {"name": "custom:x", "override": True}])
    defines = testing.call(plugin, "initialize", {"protocol_version": PROTOCOL_VERSION})[0]["capabilities"][
        "defines"
    ]
    assert defines == {"nodes": [{"name": "custom:note"}, {"name": "custom:x", "override": True}]}

# lsdocs-plugin

Write [lsdocs](../../../ROADMAP.md) plugins in Python.

```python
from lsdocs_plugin import Node, Plugin, Scope, Stage

plugin = Plugin("shout", "0.1.0")

@plugin.hook("shout", scope=Scope.DOCUMENT, stage=Stage.DECORATE,
             reads=[Node.TEXT], writes=[Node.TEXT])
def shout(params, ctx):
    doc = params["document"]
    for node in doc["children"]:
        if node["type"] == "text":
            node["value"] = node["value"].upper()
    return doc

if __name__ == "__main__":
    plugin.serve()
```

Use it from `lsdocs.toml`:

```toml
[[plugins]]
name = "shout"
runtime = "python"
module = "shout"
```

A hook declares what it reads and writes, always (`[]` for nothing): `Node`
kinds, `Custom`, `Directive`, `Role` (`Role("py:*")` for a domain),
`Metadata`, `Collection(name, shape)`, `ALL_NODES` and `DOCUMENTS`; data
items as dicts (`{"node": "heading"}`) work too. A hook result's
`"entries"` maps each collection it writes to a list of values;
`ctx.entries(collection)` reads one it declares in `reads` (`{"from",
"source", "value"}` each, stamped by the host), and
`ctx.is_unread(collection)` says whether nobody reads one it writes. Files
go into the site as entries of `FILES` (`{"path", "content"}`, `content`
being `{"bytes": data}` or what `ctx.stash.write(path, data)` returns);
rendered pages arrive in `PAGES`. A renderer declares the collections it
reads and writes (`@plugin.render(formats=..., reads=..., writes=...)`), a
parser the directives and roles its format builds in
(`@plugin.parse(extensions=..., directives=..., roles=...)`).

Handlers may be `async def`. Coroutines run on one event loop shared by all
calls, so loop-bound objects (client sessions, locks) can be reused across
documents. Raise `max_concurrency` (`Plugin("x", max_concurrency=8)`) to let
async handlers overlap.

`lsdocs_plugin.testing` runs handlers in-process for unit tests
(`collections=` and `stash=` deliver entries and set the stash), and
`testing.run(plugin, documents)` runs every hook, delivering collections
between them.
`examples/transform_toc.py` is a full plugin: a Python port of the
first-party table-of-contents transformer.

## Development

```sh
nur test python   # from the repository root: builds the extension, runs pytest
```

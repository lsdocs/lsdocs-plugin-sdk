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

Handlers may be `async def`. Coroutines run on one event loop shared by all
calls, so loop-bound objects (client sessions, locks) can be reused across
documents. Raise `max_concurrency` (`Plugin("x", max_concurrency=8)`) to let
async handlers overlap.

`lsdocs_plugin.testing` runs handlers in-process for unit tests.
`examples/transform_toc.py` is a full plugin: a Python port of the
first-party table-of-contents transformer.

## Development

```sh
nur test python   # from the repository root: builds the extension, runs pytest
```

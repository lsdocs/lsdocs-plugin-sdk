# lsdocs-plugin

Write [lsdocs](https://lsdocs.github.io) plugins in Python.

```python
from lsdocs_plugin import Node, Plugin, Scope, Stage

plugin = Plugin("shout", "0.1.0")

@plugin.hook("shout", scope=Scope.DOCUMENT, stage=Stage.LAYOUT,
             reads=[Node.TEXT], writes=[Node.TEXT])
def shout(params, ctx):
    doc = params["document"]
    for node in doc["children"]:
        if node["type"] == "text":
            node["value"] = node["value"].upper()
    return doc

if __name__ == "__main__":
    plugin.main()
```

Use it from `lsdocs.toml` with the command that starts it, such as uv
running the script (or a package's entry point, `["uv", "run", "shout"]`;
or `["uvx", "lsdocs-shout"]` for a published one):

```toml
[[plugins]]
name = "shout"
command = ["uv", "run", "shout.py"]
```

`plugin.main()` is the program's command line: no arguments (or
`run-plugin`) serves the plugin, `--version` prints its version and the
protocol's, `--help` lists its commands. A command is a command-line tool
the plugin offers, run as `lsdocs <name> [args...]` in a project that uses
the plugin, or as `python shout.py <name> [args...]` anywhere:

```python
import os

@plugin.command("count", "Count the words in the files given")
def count(args, cwd, ctx):
    for name in args:
        with open(os.path.join(cwd, name)) as f:
            print(name, len(f.read().split()))
    return 0  # the exit code
```

Its handler gets the arguments untouched, the user's working directory
(resolve paths against it: under lsdocs the plugin runs in the project's
directory) and
the context, may read stdin and print to stdout, and returns the exit code.

If the command is about the plugin's own part of a project, such as the
fonts of its output, pass `each=True`. lsdocs then runs it for each of
several plugins that offer it and say so; else a second one is an error.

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

A build makes one format or more, and the hooks run for each. A hook that
lists `FORMAT` in its `reads` has `ctx.format` (`{"name", "markup"}`), and one
with `formats=["html"]` runs only for those. `@plugin.draw("button",
markups=["html"])` says how a node kind the plugin defines looks: it returns
a list of strings in that markup and of nodes the renderer draws, such as
the node's children.

Handlers may be `async def`. Coroutines run on one event loop shared by all
calls, so loop-bound objects (client sessions, locks) can be reused across
documents. Raise `max_concurrency` (`Plugin("x", max_concurrency=8)`) to let
async handlers overlap.

`lsdocs_plugin.testing` runs handlers in-process for unit tests
(`collections=` and `stash=` deliver entries and set the stash),
`testing.run(plugin, documents)` runs every hook, delivering collections
between them, and `testing.run_command(argv, name, args)` runs a command
in a plugin program as the host does.
`examples/transform_toc.py` is a full plugin: a Python port of the
first-party table-of-contents transformer.

## Development

```sh
nur test python   # from the repository root: builds the extension, runs pytest
```

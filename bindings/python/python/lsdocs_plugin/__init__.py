"""Write lsdocs plugins in Python.

A plugin is a :class:`Plugin` with handlers registered by decorator. Each
handler receives the request params (a dict shaped like the protocol schema)
and a ``Context``, and returns the result::

    from lsdocs_plugin import Node, Plugin, Scope, Stage

    plugin = Plugin("shout", "0.1.0")

    @plugin.hook("shout", scope=Scope.DOCUMENT, stage=Stage.LAYOUT,
                 reads=[Node.TEXT], writes=[Node.TEXT])
    def shout(params, ctx):
        doc = params["document"]
        for node in doc["children"]:
            if node["type"] == "text":
                node["value"] = node["value"].upper()
        return doc  # the bare document is shorthand for {"document": doc}

    if __name__ == "__main__":
        plugin.main()

A hook declares what it reads and writes, always (an empty list for
nothing): :class:`Node` kinds, :class:`Custom` kinds, :class:`Directive`
and :class:`Role` syntax, :class:`Metadata` keys, :class:`Collection`
entries, :data:`DOCUMENTS` and :data:`FORMAT`; data items in wire form (dicts such as
``{"node": "heading"}``) work too. Its handler gets ``{"hook",
"document"}`` (a project hook only ``{"hook"}``) and returns:

- a document hook that writes no node kind: a map ``{"metadata": {...},
  "entries": {...}}`` (a ``None`` metadata value removes the key);
  returning a document is an error;
- a document hook that writes a node kind: the changed document (alone,
  or under ``"document"``), with ``"entries"`` if it adds any;
- a project hook: ``{"entries", "documents"}``.

A node's ``"span"`` is a byte range in the document's file, or with a
``"source"``, in the file of that index in the document's ``"sources"``:
only add to the end of that list. A diagnostic may have a node's span as
it is.

A ``code_block`` may have ``"children"``, its ``"value"`` again as inline
nodes with links in it. A hook that changes ``"value"`` changes them too, or
removes them; one that changes text in general leaves both alone.

Any of them may add ``"diagnostics"`` and ``"dependencies"``. ``entries``
maps each collection the hook writes to a list of values; the host stamps
each with the plugin and the document it came from. A hook reads a
collection it declares with ``ctx.entries(collection)``: a list of
``{"from", "source", "value"}`` in the host's order. A plugin writes a
file into the site by adding an entry to :data:`FILES` whose ``content``
is ``{"bytes": data}`` or a file it wrote to its stash
(``ctx.stash.write(path, data)``). ``ctx.is_unread(collection)`` says
whether nobody reads a collection the plugin writes, so the work can be
skipped. Definitions (node kinds, directives, roles) are declared with
:meth:`Plugin.defines`.

A build makes one format or more (HTML, PDF, ...), and the hooks run for
each of them. What a hook does is the same for all unless it reads
:data:`FORMAT`: ``ctx.format`` is then the one it runs for, a dict of its
``name`` and its ``markup``. A hook with ``formats=["html"]`` runs only for
those.

A plugin draws the node kinds it defines with :meth:`Plugin.draw`, for
every renderer of a markup it knows.

Shorthand results: ``parse`` handlers may return just the document;
``render`` may return a ``str`` or ``bytes`` (taken as ``output``, with
``extension`` set to the format).

Handlers may be ``async def``: coroutines run on one event loop shared by
all calls, so loop-bound objects (client sessions, locks) can be reused::

    @plugin.hook("check-links", scope=Scope.DOCUMENT, stage=Stage.LAYOUT,
                 reads=[Node.LINK], writes=[Metadata("broken-links")])
    async def check_links(params, ctx):
        async with session.head(url) as response: ...

Handlers run one at a time unless ``max_concurrency`` is raised, which lets
async handlers overlap. The protocol itself (framing, handshake,
cancellation, shutdown) is handled in Rust.
"""

from __future__ import annotations

import enum
import os
import signal
import sys
import threading
from collections.abc import Callable, Iterable
from dataclasses import dataclass
from typing import Any, NoReturn, TypeVar

from . import _aio, _native
from ._native import PROTOCOL_VERSION, Context

__all__ = [
    "ALL_NODES",
    "DOCUMENTS",
    "FILES",
    "FORMAT",
    "PAGES",
    "PROTOCOL_VERSION",
    "Collection",
    "Context",
    "Custom",
    "Directive",
    "Handler",
    "Metadata",
    "Node",
    "Plugin",
    "Priority",
    "Role",
    "Scope",
    "Stage",
]


class Scope(enum.Enum):
    """What a hook runs on."""

    DOCUMENT = "document"
    """Once per document."""
    PROJECT = "project"
    """Once per project."""


class Stage(enum.Enum):
    """The phase of the build a hook runs in; stages run in this order."""

    GENERATE = "generate"
    """Bring pages into being; every later stage sees every page."""
    DRAFT = "draft"
    """Bring in content: expand placeholders."""
    EDIT = "edit"
    """Check references and turn them into links."""
    LAYOUT = "layout"
    """Presentation on the final tree: toc, nav, highlighting."""
    INDEX = "index"
    """After render: project files that point into every page."""
    AUDIT = "audit"
    """After index: checks on what goes out."""


class Priority(enum.IntEnum):
    """Named hook priorities: a hook's order within its stage, lower
    first. Any int from 0 to 999 is allowed; the default is ``NORMAL``."""

    FIRST = 100
    """Before nearly everything else in the stage."""
    EARLY = 300
    """Rewriting content others read."""
    NORMAL = 500
    """The default."""
    LATE = 700
    """Reading what the earlier hooks produced."""
    LAST = 900
    """After nearly everything else in the stage."""


class Node(enum.Enum):
    """A core node kind of the document tree, e.g. ``Node.HEADING``."""

    # The Rust SDK's list, in its order (a test compares them).
    SECTION = "section"
    HEADING = "heading"
    PARAGRAPH = "paragraph"
    LIST = "list"
    LIST_ITEM = "list_item"
    BLOCK_QUOTE = "block_quote"
    CODE_BLOCK = "code_block"
    TABLE = "table"
    TABLE_ROW = "table_row"
    TABLE_CELL = "table_cell"
    THEMATIC_BREAK = "thematic_break"
    RAW = "raw"
    TEXT = "text"
    EMPHASIS = "emphasis"
    STRONG = "strong"
    SUBSCRIPT = "subscript"
    SUPERSCRIPT = "superscript"
    INLINE_CODE = "inline_code"
    LINK = "link"
    IMAGE = "image"
    LINE_BREAK = "line_break"
    ADMONITION = "admonition"
    DEFINITION_LIST = "definition_list"
    DEFINITION_TERM = "definition_term"
    DEFINITION_DESCRIPTION = "definition_description"
    FOOTNOTE_REFERENCE = "footnote_reference"
    FOOTNOTE_DEFINITION = "footnote_definition"
    MATH = "math"
    FIGURE = "figure"
    CAPTION = "caption"
    ANCHOR = "anchor"
    PENDING_REFERENCE = "pending_reference"
    OBJECT_TARGET = "object_target"

    @property
    def _data(self) -> dict[str, Any]:
        return {"node": self.value}


@dataclass(frozen=True)
class Custom:
    """A plugin-defined node kind (``custom:<kind>``)."""

    kind: str

    def __post_init__(self) -> None:
        _native.check_data(self._data)

    @property
    def _data(self) -> dict[str, Any]:
        return {"node": f"custom:{self.kind}"}


@dataclass(frozen=True)
class Directive:
    """A directive's node (``directive:<name>``), as a parser builds it."""

    name: str

    def __post_init__(self) -> None:
        _native.check_data(self._data)

    @property
    def _data(self) -> dict[str, Any]:
        return {"directive": self.name}


@dataclass(frozen=True)
class Role:
    """A role's node (``role:<name>``), as a parser builds it; ``"py:*"``
    stands for every role of the ``py`` domain."""

    name: str

    def __post_init__(self) -> None:
        _native.check_data(self._data)

    @property
    def _data(self) -> dict[str, Any]:
        return {"role": self.name}


@dataclass(frozen=True)
class Metadata:
    """A document metadata key."""

    key: str

    def __post_init__(self) -> None:
        _native.check_data(self._data)

    @property
    def _data(self) -> dict[str, Any]:
        return {"metadata": self.key}


@dataclass(frozen=True, eq=False)
class Collection:
    """A named collection: entries hooks write for others to read, each
    fitting ``shape`` (the protocol's shape, written as JSON: ``"string"``,
    ``{"list": "integer"}``, ``{"record": {"title": "string", "n":
    {"optional": "integer"}}}``, ...). A writer declares the shape it
    writes and a reader the shape it reads; the host checks that the two
    fit. Read it with ``ctx.entries(collection)``."""

    name: str
    shape: Any = "any"

    def __post_init__(self) -> None:
        _native.check_data(self._data)

    @property
    def _data(self) -> dict[str, Any]:
        return {"collection": {"name": self.name, "shape": self.shape}}


@dataclass(frozen=True)
class _Item:
    data: tuple[str, Any]

    @property
    def _data(self) -> dict[str, Any]:
        key, value = self.data
        return {key: value}


ALL_NODES = _Item(("node", "*"))
"""Every node kind: as a write, the hook may change any node."""
DOCUMENTS = _Item(("documents", {}))
"""The set of documents itself (a project hook that generates documents)."""
FORMAT = _Item(("format", {}))
"""The format the hook runs for (as a read), for ``ctx.format``."""
PAGES = Collection("pages", _native.PAGES_SHAPE)
"""The host's collection of rendered pages: ``{source, path, metadata}``."""
FILES = Collection("files", _native.FILES_SHAPE)
"""The host's collection of files to write into the site: ``{path,
content}``, with ``content`` ``{"bytes": data}`` or a stash file."""


def _data_list(items: Iterable[Any] | None) -> list[dict[str, Any]] | None:
    if items is None:
        return None
    out = []
    for item in items:
        if isinstance(item, dict):
            _native.check_data(item)
            out.append(item)
            continue
        try:
            out.append(item._data)
        except AttributeError:
            raise TypeError(
                "reads and writes are lists of Node kinds, Custom, Directive, Role, Metadata, "
                "Collection, ALL_NODES, DOCUMENTS and FORMAT (or data items as dicts)"
            ) from None
    return out


Handler = Callable[[dict[str, Any], Context], Any]
"""A handler: ``(params, ctx) -> result``, or an ``async def`` returning it."""

F = TypeVar("F", bound=Handler)
C = TypeVar("C", bound=Callable[[list[str], str, Context], Any])


class Plugin:
    """An lsdocs plugin: a name, a version and its handlers."""

    def __init__(
        self,
        name: str,
        version: str = "0.0.0",
        *,
        max_concurrency: int = 1,
        config_files: Iterable[str] = (),
    ) -> None:
        self.name = name
        self.version = version
        self._native = _native.NativePlugin(name, version, max_concurrency, list(config_files))

    def hook(
        self,
        id: str,
        *,
        scope: Scope,
        stage: Stage,
        reads: Iterable[Any] | None = None,
        writes: Iterable[Any] | None = None,
        priority: int = Priority.NORMAL,
        formats: Iterable[str] = (),
    ) -> Callable[[F], F]:
        """Registers a hook: ``id`` is unique within the plugin. ``reads``
        and ``writes`` list the data it reads and writes (see the module
        docs); both are required, an empty list meaning nothing, and
        leaving one out raises ``ValueError``. A document hook that writes
        a node kind is a rewrite hook and returns a document. A document
        hook is only sent documents containing a node kind it reads.
        ``priority`` is its order within its stage, lower first (see
        :class:`Priority`). ``formats`` names the formats it runs for,
        every one if there is none. See the module docs for
        what the handler gets and returns."""
        # Stage(...) takes the enum or its value, and names an unknown stage.
        decl: dict[str, Any] = {"id": id, "scope": scope.value, "stage": Stage(stage).value}
        if reads is not None:
            decl["reads"] = _data_list(reads)
        if writes is not None:
            decl["writes"] = _data_list(writes)
        if int(priority) != Priority.NORMAL:
            decl["priority"] = int(priority)
        if names := list(formats):
            decl["formats"] = names
        # Checked now, so a bad declaration fails where it is written.
        _native.check_hook(decl)

        def register(func: F) -> F:
            self._native.add_hook(decl, _aio.adapt(func))
            return func

        return register

    def defines(
        self,
        *,
        nodes: Iterable[str | dict[str, Any]] = (),
        directives: Iterable[dict[str, Any]] = (),
        roles: Iterable[dict[str, Any]] = (),
    ) -> None:
        """Declares what the plugin defines: node kinds (``"custom:<kind>"``,
        or ``{"name": ..., "override": True}``), block directives and inline
        roles (dicts shaped like the protocol's ``DirectiveSyntax`` and
        ``RoleSyntax``, plus ``"override"``). Each may have a ``"description"``
        (Markdown, shown in editors' completion menus and on hover), and a
        directive's option is its kind (``"flag"``) or
        ``{"kind": "flag", "description": ...}``."""
        self._native.set_defines(
            {
                "nodes": [{"name": n} if isinstance(n, str) else n for n in nodes],
                "directives": list(directives),
                "roles": list(roles),
            }
        )

    def parse(
        self,
        *,
        extensions: Iterable[str],
        directives: Iterable[dict[str, Any]] = (),
        roles: Iterable[dict[str, Any]] = (),
    ) -> Callable[[F], F]:
        """Registers the parser for files with these extensions (no dot).
        ``directives`` and ``roles`` are the ones the format builds in
        (dicts shaped like the protocol's ``DirectiveSyntax`` and
        ``RoleSyntax``, descriptions included, as for :meth:`defines`)."""
        exts = list(extensions)
        builtins = {"directives": list(directives), "roles": list(roles)}

        def register(func: F) -> F:
            self._native.set_parse(exts, _aio.adapt(func), builtins)
            return func

        return register

    def render(
        self,
        *,
        formats: Iterable[str | dict[str, Any]],
        reads: Iterable[Any] = (),
        writes: Iterable[Any] = (),
        draws: Iterable[str] = (),
    ) -> Callable[[F], F]:
        """Registers the renderer for these output formats: each is its
        name, or a dict of its ``name``, its ``markup`` (``"typst"`` for
        PDF; the name if left out), ``separate`` (its files go to a
        directory of their own) and ``pages`` (``False`` if a document does
        not become a file of its own). ``params["format"]`` is a dict of
        the ``name`` and the ``markup``. ``reads`` are
        the :class:`Collection` s it reads (complete before it renders,
        through ``ctx.entries``); ``writes`` those it adds entries to (a
        result's ``"entries"``).

        What plugins draw (see :meth:`draw`) already stands in the place
        of their nodes, and ``ctx.drawn_files`` are the files it names.
        ``draws`` lists the kinds (``"custom:button"``) that the renderer
        draws itself instead."""
        fmts = list(formats)
        reads_ = _data_list(reads) or []
        writes_ = _data_list(writes) or []
        draws_ = list(draws)

        def register(func: F) -> F:
            self._native.set_render(fmts, _aio.adapt(func), reads_, writes_, draws_)
            return func

        return register

    def draw(self, kind: str, *, markups: Iterable[str]) -> Callable[[F], F]:
        """Registers how ``custom:<kind>``, which the plugin defines (see
        :meth:`defines`), looks in these markups (``"html"``, ``"latex"``,
        ``"typst"``), for every renderer that writes one of them.

        The handler gets ``{"node", "format", "source"}``: the node, a dict
        of the format's ``name`` and ``markup``, and the path of the
        document. It returns what stands for the node: a list of strings in
        that markup, and of nodes that the renderer draws, usually the
        node's children::

            @plugin.draw("keys", markups=["html"])
            def keys(params, ctx):
                return ["<kbd>", *params["node"].get("children", []), "</kbd>"]

        It returns ``None`` if it does not draw this one, or ``{"nodes",
        "files", "diagnostics", "dependencies"}`` to add the files that the
        nodes name (``{"path", "content"}``) and the files it read."""
        names = list(markups)

        def register(func: F) -> F:
            self._native.add_draw(kind, names, _aio.adapt(func))
            return func

        return register

    @property
    def capabilities(self) -> dict[str, Any]:
        """The capabilities reported to the host."""
        return self._native.capabilities()

    def command(self, name: str, summary: str, *, each: bool = False) -> Callable[[C], C]:
        """Declares a command, a command-line tool the plugin offers: run
        as ``lsdocs <name> [args...]`` in a project that uses the plugin, or
        as ``<program> <name> [args...]`` (see :meth:`main`). ``name`` is
        lowercase letters, digits and ``-``, starting with a letter;
        ``summary`` is one line of plain text.

        The handler is ``func(args, cwd, ctx)``: the arguments after the
        name (untouched), the user's working directory, and a
        ``Context``. It returns the exit code (``None`` is 0) and may
        read stdin and ``print()`` to stdout; an exception prints its
        traceback and exits 1.

        ``each`` is for a command about the plugin's own part of a project,
        such as the fonts of its output: if more than one plugin offers the
        command and all of them set it, lsdocs runs it for each of them.
        """

        def register(func: C) -> C:
            handler = _aio.adapt(func)

            def run(args: list[str], cwd: str, ctx: Context) -> int:
                try:
                    code = handler(list(args), cwd, ctx)
                finally:
                    sys.stdout.flush()
                    sys.stderr.flush()
                return 0 if code is None else int(code)

            self._native.add_command(name, summary, run, each)
            return func

        return register

    def serve(self) -> None:
        """Runs the plugin until the host is done with it.

        Talks to the host over stdin/stdout, or over the pipe in
        ``LSDOCS_PIPE``. Over stdin/stdout, ``print()`` output goes to
        stderr from here on, so it cannot corrupt the protocol stream; over
        the pipe, stdout stays the user's (for commands).
        """
        if "LSDOCS_PIPE" not in os.environ:
            sys.stdout.flush()
            sys.stdout = sys.stderr
        # Handlers run on worker threads while the main thread waits in native
        # code, where Python's SIGINT handler (it only sets a flag for the
        # main thread) never runs; so Ctrl+C ends the process, as the host
        # leaves it to the plugin.
        if threading.current_thread() is threading.main_thread():
            signal.signal(signal.SIGINT, signal.SIG_DFL)
        _native.serve(self._native)

    def main(self) -> NoReturn:
        """The program's command line, over ``sys.argv[1:]``, then exits:
        ``run-plugin`` (or no arguments) serves (see :meth:`serve`); a
        command's name runs it standalone (no project, default settings);
        ``--version`` prints the version and the protocol version;
        ``--help`` lists these and the commands; anything else is a usage
        error (exit 2).
        """
        args = sys.argv[1:]
        if args in ([], ["run-plugin"]):
            self.serve()
            sys.exit(0)
        code = _native.main(self._native, args)
        sys.stdout.flush()
        sys.exit(code if 0 <= code <= 255 else 1)

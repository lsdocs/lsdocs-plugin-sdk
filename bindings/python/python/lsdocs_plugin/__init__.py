"""Write lsdocs plugins in Python.

A plugin is a :class:`Plugin` with handlers registered by decorator. Each
handler receives the request params (a dict shaped like the protocol schema)
and a :class:`Context`, and returns the result::

    from lsdocs_plugin import Node, Plugin, Scope, Stage

    plugin = Plugin("shout", "0.1.0")

    @plugin.hook("shout", scope=Scope.DOCUMENT, stage=Stage.DECORATE,
                 reads=[Node.TEXT], writes=[Node.TEXT])
    def shout(params, ctx):
        doc = params["document"]
        for node in doc["children"]:
            if node["type"] == "text":
                node["value"] = node["value"].upper()
        return doc  # the bare document is shorthand for {"document": doc}

    if __name__ == "__main__":
        plugin.serve()

A hook declares what it reads and writes (:class:`Node` kinds,
:class:`Metadata` keys, :class:`Export` names, :data:`DOCUMENTS`,
:data:`ANY`; leaving ``reads`` or ``writes`` out means anything, so a hook
that does not say what it writes is a rewrite hook). Its handler gets
``{"hook", "document"}`` (a project hook only ``{"hook"}``) and returns:

- a document hook that writes no node kind (nor :data:`ANY`): a map
  ``{"metadata": {...}, "exports": {...}}`` (a ``None`` metadata value
  removes the key); returning a document is an error;
- a document hook that writes a node kind or :data:`ANY`: the changed
  document (alone, or under ``"document"``);
- a project hook: ``{"exports", "documents", "files"}``.

Any of them may add ``"diagnostics"`` and ``"dependencies"``. A hook reads
an export it declares with ``ctx.export(handle)``, which returns the value
as delivered (for a per-document export, a dict from document source to
value). Definitions (node kinds, directives, roles) are declared with
:meth:`Plugin.defines`.

Shorthand results: ``parse`` handlers may return just the document;
``render`` may return a ``str`` or ``bytes`` (taken as ``output``, with
``extension`` set to the format). The older ``read``, ``transform`` and
``render_all`` (a list of files may be returned) still work but are
deprecated: declare hooks instead.

Handlers may be ``async def``: coroutines run on one event loop shared by
all calls, so loop-bound objects (client sessions, locks) can be reused::

    @plugin.hook("check-links", scope=Scope.DOCUMENT, stage=Stage.DECORATE,
                 reads=[Node.LINK], writes=[Metadata("broken-links")])
    async def check_links(params, ctx):
        async with session.head(url) as response: ...

Handlers run one at a time unless ``max_concurrency`` is raised, which lets
async handlers overlap. The protocol itself (framing, handshake,
cancellation, shutdown) is handled in Rust.
"""

from __future__ import annotations

import enum
import sys
import warnings
from collections.abc import Callable, Iterable
from dataclasses import dataclass
from typing import Any, TypeVar

from . import _aio, _native
from ._native import PROTOCOL_VERSION, Context

__all__ = [
    "ANY",
    "DOCUMENTS",
    "PROTOCOL_VERSION",
    "Context",
    "Custom",
    "Export",
    "Handler",
    "Metadata",
    "Node",
    "Plugin",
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

    STRUCTURE = "structure"
    """Shapes the document tree."""
    RESOLVE = "resolve"
    """Resolves references and collects project data."""
    DECORATE = "decorate"
    """Adds to the resolved documents."""
    ASSEMBLE = "assemble"
    """Puts together what rendering needs."""


# One member per core node kind (``Node.SECTION``, ``Node.LIST_ITEM``, ...),
# from the Rust SDK's list, so the two cannot drift apart.
Node = enum.Enum("Node", {kind.upper(): kind for kind in _native.NODE_KINDS})  # type: ignore[misc]
Node.__doc__ = "A core node kind of the document tree, e.g. ``Node.HEADING``."
Node.__module__ = __name__
Node._data = property(lambda self: {"node": self.value})  # type: ignore[attr-defined]


@dataclass(frozen=True)
class Custom:
    """A plugin-defined node kind (``custom:<kind>``)."""

    kind: str

    def __post_init__(self) -> None:
        _native.check_data("node", f"custom:{self.kind}")

    @property
    def _data(self) -> dict[str, Any]:
        return {"node": f"custom:{self.kind}"}


@dataclass(frozen=True)
class Metadata:
    """A document metadata key."""

    key: str

    def __post_init__(self) -> None:
        _native.check_data("metadata", self.key)

    @property
    def _data(self) -> dict[str, Any]:
        return {"metadata": self.key}


@dataclass(frozen=True)
class Export:
    """A named export: what a hook writes for other hooks to read. A
    document hook writes one value per document, a project hook one value;
    a hook that reads it gets it with ``ctx.export(handle)``."""

    name: str

    def __post_init__(self) -> None:
        _native.check_data("export", self.name)

    @property
    def _data(self) -> dict[str, Any]:
        return {"export": self.name}


@dataclass(frozen=True)
class _Marker:
    key: str

    @property
    def _data(self) -> dict[str, Any]:
        return {self.key: {}}


ANY = _Marker("any")
"""Anything: as a read, every other hook's data; as a write, anything."""
DOCUMENTS = _Marker("documents")
"""The set of documents itself (a project hook that generates documents)."""


def _data_list(items: Iterable[Any] | None) -> list[dict[str, Any]] | None:
    if items is None:
        return None
    try:
        return [item._data for item in items]
    except AttributeError:
        raise TypeError(
            "reads and writes are lists of Node kinds, Custom, Metadata, Export, DOCUMENTS and ANY"
        ) from None


def _deprecated(old: str) -> None:
    warnings.warn(
        f"Plugin.{old} is deprecated: declare a hook with Plugin.hook",
        DeprecationWarning,
        stacklevel=3,
    )


Handler = Callable[[dict[str, Any], Context], Any]
"""A handler: ``(params, ctx) -> result``, or an ``async def`` returning it."""

F = TypeVar("F", bound=Handler)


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
        before: Iterable[str] = (),
        after: Iterable[str] = (),
    ) -> Callable[[F], F]:
        """Registers a hook: ``id`` is unique within the plugin. ``reads``
        and ``writes`` list the :class:`Node` kinds, :class:`Custom` kinds,
        :class:`Metadata` keys, :class:`Export` names, :data:`DOCUMENTS` and
        :data:`ANY` it reads and writes; leave one out to mean anything (so a
        document hook without ``writes`` may write anything: it is a rewrite
        hook and returns a document). A document hook is only sent documents containing a node kind it reads. ``before``
        and ``after`` are hooks it must run before or after, as
        ``"<plugin>/<id>"`` or ``"<plugin>/*"``. See the module docs for
        what the handler gets and returns."""
        decl: dict[str, Any] = {"id": id, "scope": scope.value, "stage": stage.value}
        if reads is not None:
            decl["reads"] = _data_list(reads)
        if writes is not None:
            decl["writes"] = _data_list(writes)
        decl["before"] = list(before)
        decl["after"] = list(after)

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
        ``RoleSyntax``, plus ``"override"``)."""
        self._native.set_defines(
            {
                "nodes": [{"name": n} if isinstance(n, str) else n for n in nodes],
                "directives": list(directives),
                "roles": list(roles),
            }
        )

    def parse(self, *, extensions: Iterable[str]) -> Callable[[F], F]:
        """Registers the parser for files with these extensions (no dot)."""
        exts = list(extensions)

        def register(func: F) -> F:
            self._native.set_parse(exts, _aio.adapt(func))
            return func

        return register

    def read(self, func: F | None = None) -> Any:
        """Deprecated: declare a hook (:meth:`hook`) instead.

        Registers the ``parse/transform/each`` handler, run on every
        document (reading it, not changing it) before :meth:`transform`.
        Usable as ``@plugin.read`` or ``@plugin.read()``."""
        _deprecated("read")

        def register(f: F) -> F:
            self._native.set_read(_aio.adapt(f))
            return f

        return register(func) if func is not None else register

    def transform(self, *, nodes: Iterable[str] = ()) -> Callable[[F], F]:
        """Deprecated: declare a hook (:meth:`hook`) instead.

        Registers the transformer (``render/transform/each``). ``nodes`` are the node kinds it looks
        at (e.g. ``["heading", "custom:toc"]``); documents without any of them
        are not sent. Empty means every document."""
        _deprecated("transform")
        kinds = list(nodes)

        def register(func: F) -> F:
            self._native.set_apply(kinds, _aio.adapt(func))
            return func

        return register

    def render(self, *, formats: Iterable[str]) -> Callable[[F], F]:
        """Registers the renderer for these output formats."""
        fmts = list(formats)

        def register(func: F) -> F:
            self._native.set_render(fmts, _aio.adapt(func))
            return func

        return register

    def render_all(self, func: F) -> F:
        """Deprecated: declare a project hook in the ``assemble`` stage
        (:meth:`hook`) instead.

        Registers the ``render/transform/all`` handler, called once after
        every page is rendered with the list of rendered pages
        (``{"format", "pages": [{"source", "path", "metadata", "data"}]}``,
        ``data`` being what the page's render returned as ``data``, if
        anything). It
        returns files no single page makes: ``{"files": [{"path", "output"}]}`` or just
        the list, each ``output`` a ``str`` or ``bytes``. Only used with a
        renderer (:meth:`render`)."""
        _deprecated("render_all")
        self._native.set_render_all(_aio.adapt(func))
        return func

    @property
    def capabilities(self) -> dict[str, Any]:
        """The capabilities reported to the host."""
        return self._native.capabilities()

    def serve(self) -> None:
        """Runs the plugin until the host is done with it.

        Talks to the host over stdin/stdout, or over the pipe in
        ``LSDOCS_PIPE``. ``print()`` output goes to stderr from here on, so
        it cannot corrupt the protocol stream.
        """
        sys.stdout.flush()
        sys.stdout = sys.stderr
        _native.serve(self._native)

"""Run a plugin's handlers in-process, as the host would, for tests.

Each function returns ``(result, events)``: the handler's result normalized
to the full protocol shape, and the events it sent (log lines, progress,
diagnostics) as dicts with a ``kind`` key::

    from lsdocs_plugin import testing

    result, events = testing.parse(plugin, "a.txt", "hello")
    assert result["document"]["children"][0]["value"] == "hello"

:func:`run` runs every hook over a set of documents, delivering the
collections between them as the host does.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any

from . import Plugin, _native

Result = tuple[dict[str, Any], list[dict[str, Any]]]


@dataclass
class CommandRun:
    """What :func:`run_command` got back."""

    exit_code: int
    """The exit code the ``command`` request returned."""
    status: int | None
    """The program's exit status (None if a signal ended it)."""
    stdout: bytes
    stderr: bytes


def run_command(
    argv: list[str], name: str, args: list[str] | None = None, cwd: str = "."
) -> CommandRun:
    """Runs the command ``name`` in the plugin program ``argv`` as the host
    does: starts it with ``LSDOCS_PIPE`` set (stdin closed, output
    captured) and sends ``command`` over the pipe after ``initialize``."""
    exit_code, status, stdout, stderr = _native.command_over_pipe(
        list(argv), name, list(args or []), cwd
    )
    return CommandRun(exit_code, status, stdout, stderr)


def call(
    plugin: Plugin,
    method: str,
    params: dict[str, Any] | None = None,
    *,
    project: dict[str, Any] | None = None,
    site: dict[str, Any] | None = None,
    settings: Any = None,
    config: dict[str, str] | None = None,
    collections: dict[str, list[dict[str, Any]]] | None = None,
    stash: str | None = None,
) -> Result:
    """Calls ``method`` (``"parse"``, ``"render"``, ``"draw"``,
    ``"hook/document"``, ``"hook/project"`` or ``"initialize"``) with
    ``params``. ``settings`` are given to the handler as ``ctx.settings``;
    without them, the plugin's ``config_files`` are read from
    ``config["dir"]`` (``config`` is ``ctx.config``: ``dir`` and ``name``).
    ``project`` and ``site`` are ``ctx.project`` (``root``, ``source_dir``,
    ``files``) and ``ctx.site`` (``title``, ``base_url``). ``collections``
    maps collection names to the entries the host delivers before the call,
    each ``{"from", "source", "value"}`` (``from`` defaults to ``"test"``).
    The ``"format"`` of ``params`` may be a name alone; it is HTML if left
    out. ``stash`` is the session's stash directory (``ctx.stash``)."""
    return _native.call(
        plugin._native, method, params, site, settings, config, project, collections, stash
    )


def parse(plugin: Plugin, source: str, text: str, **kwargs: Any) -> Result:
    """Parses ``text`` as the file ``source``."""
    return call(plugin, "parse", {"source": source, "text": text}, **kwargs)


def render(plugin: Plugin, document: dict[str, Any], format: Any = "html", **kwargs: Any) -> Result:
    """Renders ``document`` to ``format`` (a name, or a dict of ``name`` and
    ``markup``). ``output`` is returned as bytes."""
    return call(plugin, "render", {"document": document, "format": format}, **kwargs)


def draw(
    plugin: Plugin, nodes: list[dict[str, Any]], format: Any = "html", **kwargs: Any
) -> Result:
    """Has ``plugin`` draw ``nodes`` in ``format`` (a name, or a dict of
    ``name`` and ``markup``). ``drawn`` has an item for each: the list of
    nodes that stands for it, or ``None``."""
    params = {"nodes": nodes, "format": format, "source": kwargs.pop("source", "a.md")}
    return call(plugin, "draw", params, **kwargs)


def hook_document(plugin: Plugin, hook: str, document: dict[str, Any], **kwargs: Any) -> Result:
    """Runs the document hook ``hook`` on ``document``. The result is the
    protocol's: ``document`` (if it changed the tree), ``metadata``,
    ``entries``, ``diagnostics`` and ``dependencies``."""
    return call(plugin, "hook/document", {"hook": hook, "document": document}, **kwargs)


def hook_project(plugin: Plugin, hook: str, **kwargs: Any) -> Result:
    """Runs the project hook ``hook``. Give the collections it reads as
    ``collections={name: [entry, ...]}``. The result is the protocol's:
    ``entries``, ``documents``, ``diagnostics`` and ``dependencies``."""
    return call(plugin, "hook/project", {"hook": hook}, **kwargs)


@dataclass
class Run:
    """What :func:`run` produced."""

    documents: list[dict[str, Any]]
    """The documents after every hook, generated ones included."""
    diagnostics: list[dict[str, Any]]
    """The diagnostics the hooks reported: document hooks' by document,
    then project hooks'."""
    collections: dict[str, list[dict[str, Any]]]
    """The entries written to each collection, each ``{"from", "source",
    "value"}``."""
    events: list[dict[str, Any]] = field(default_factory=list)
    """The events the handlers sent."""

    def entries(self, name: str) -> list[dict[str, Any]]:
        """The entries written to the collection ``name``."""
        return self.collections.get(name, [])


def run(
    plugin: Plugin,
    documents: list[dict[str, Any]],
    *,
    project: dict[str, Any] | None = None,
    site: dict[str, Any] | None = None,
    settings: Any = None,
    config: dict[str, str] | None = None,
    stash: str | None = None,
) -> Run:
    """Runs every hook of ``plugin`` over ``documents`` as the host would:
    by stage, then priority, then declaration order (``index`` and
    ``audit`` hooks do not run), delivering each
    collection to its readers after its writers ran; a collection nobody
    writes is delivered empty. Entries are not checked against shapes.
    The other arguments are :func:`call`'s."""
    result, events = _native.run(plugin._native, documents, site, settings, config, project, stash)
    return Run(
        documents=result["documents"],
        diagnostics=result["diagnostics"],
        collections=result["collections"],
        events=events,
    )

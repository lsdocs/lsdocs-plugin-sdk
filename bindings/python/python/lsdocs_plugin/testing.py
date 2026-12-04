"""Run a plugin's handlers in-process, as the host would, for tests.

Each function returns ``(result, events)``: the handler's result normalized
to the full protocol shape, and the events it sent (log lines, progress,
diagnostics) as dicts with a ``kind`` key::

    from lsdocs_plugin import testing

    result, events = testing.parse(plugin, "a.txt", "hello")
    assert result["document"]["children"][0]["value"] == "hello"
"""

from __future__ import annotations

from typing import Any

from . import Plugin, _native

Result = tuple[dict[str, Any], list[dict[str, Any]]]


def call(
    plugin: Plugin,
    method: str,
    params: dict[str, Any] | None = None,
    *,
    project: dict[str, Any] | None = None,
    site: dict[str, Any] | None = None,
    settings: Any = None,
    config: dict[str, str] | None = None,
    exports: dict[str, Any] | None = None,
) -> Result:
    """Calls ``method`` (``"parse"``, ``"parse/transform/each"``,
    ``"render/transform/each"``, ``"render"``, ``"render/transform/all"``,
    ``"hook/document"``, ``"hook/project"`` or ``"initialize"``) with ``params``. ``settings`` are given to the
    handler as ``ctx.settings``; without them, the plugin's
    ``config_files`` are read from ``config["dir"]`` (``config`` is
    ``ctx.config``: ``dir`` and ``name``). ``project`` and ``site`` are
    ``ctx.project`` (``root``, ``source_dir``, ``files``) and ``ctx.site``
    (``title``, ``base_url``). ``exports`` maps export names to the values
    the host delivers before a hook runs (``"hook/document"`` and
    ``"hook/project"``)."""
    return _native.call(plugin._native, method, params, site, settings, config, project, exports)


def parse(plugin: Plugin, source: str, text: str, **kwargs: Any) -> Result:
    """Parses ``text`` as the file ``source``."""
    return call(plugin, "parse", {"source": source, "text": text}, **kwargs)


def read(plugin: Plugin, document: dict[str, Any], **kwargs: Any) -> Result:
    """Runs ``parse/transform/each`` on ``document``."""
    return call(plugin, "parse/transform/each", {"document": document}, **kwargs)


def apply(plugin: Plugin, document: dict[str, Any], collected: Any = None, **kwargs: Any) -> Result:
    """Runs the transformer on ``document`` with ``collected`` data."""
    return call(plugin, "render/transform/each", {"document": document, "collected": collected}, **kwargs)


def render(plugin: Plugin, document: dict[str, Any], format: str = "html", **kwargs: Any) -> Result:
    """Renders ``document`` to ``format``. ``output`` is returned as bytes."""
    return call(plugin, "render", {"document": document, "format": format}, **kwargs)


def render_all(
    plugin: Plugin, pages: list[dict[str, Any]], format: str = "html", **kwargs: Any
) -> Result:
    """Runs ``render/transform/all`` for ``pages`` (dicts with ``source``, ``path``
    and optional ``metadata`` and ``data``). Each file's ``output`` is returned as bytes."""
    return call(plugin, "render/transform/all", {"format": format, "pages": pages}, **kwargs)


def hook_document(plugin: Plugin, hook: str, document: dict[str, Any], **kwargs: Any) -> Result:
    """Runs the document hook ``hook`` on ``document``. The result is the
    protocol's: ``document`` (if it changed the tree), ``metadata``,
    ``exports``, ``diagnostics`` and ``dependencies``."""
    return call(plugin, "hook/document", {"hook": hook, "document": document}, **kwargs)


def hook_project(plugin: Plugin, hook: str, **kwargs: Any) -> Result:
    """Runs the project hook ``hook``. Give the exports it reads as
    ``exports={name: value}``. The result is the protocol's: ``exports``,
    ``documents``, ``files``, ``diagnostics`` and ``dependencies``."""
    return call(plugin, "hook/project", {"hook": hook}, **kwargs)

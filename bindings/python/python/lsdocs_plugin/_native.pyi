"""Type stubs for the Rust extension. Use the ``lsdocs_plugin`` API instead."""

from collections.abc import Callable
from typing import Any

PROTOCOL_VERSION: str
NODE_KINDS: list[str]
"""The core node kinds: the ``type`` strings of their nodes."""

class Context:
    """What a handler receives alongside its params."""

    @property
    def site(self) -> dict[str, Any]:
        """The site being built: ``title``, ``base_url``, ``root``,
        ``source_dir`` and ``files`` (every source file, relative to the
        source directory)."""

    @property
    def settings(self) -> dict[str, str | None] | None:
        """Each of the plugin's ``config_files`` (``{name}`` resolved)
        mapped to its text, or None if missing; None if it names none."""

    @property
    def config(self) -> dict[str, str]:
        """``dir`` (the site's ``.config/``) and ``name`` (the plugin's
        name in the site config)."""

    def entries(self, collection: Any) -> list[dict[str, Any]]:
        """The entries of a collection the running hook (or the renderer)
        declares in its reads (``collection`` is a ``Collection`` or its
        name): ``{"from", "source", "value"}`` each, in the host's order.
        Raises if it is not declared or has not been delivered."""

    @property
    def format(self) -> dict[str, str]:
        """The format of the request: its ``name`` and ``markup``. Raises
        in a hook that does not list ``FORMAT`` in its reads."""

    @property
    def drawn_files(self) -> list[dict[str, Any]]:
        """For a renderer: the files that what plugins drew on the page
        names, ``{"path", "content"}`` each."""

    def is_unread(self, collection: Any) -> bool:
        """Whether no configured plugin reads ``collection``, which this
        plugin writes: the host drops its entries."""

    @property
    def stash(self) -> Stash:
        """The plugin's stash: its directory for files it makes."""

    def log(self, level: str, message: str) -> None:
        """Logs at ``"error"``, ``"warn"``, ``"info"``, ``"debug"`` or ``"trace"``."""

    def debug(self, message: str) -> None: ...
    def info(self, message: str) -> None: ...
    def warn(self, message: str) -> None: ...
    def progress(self, message: str, percentage: int | None = None) -> None: ...
    def diagnostic(self, diagnostic: dict[str, Any]) -> None:
        """Reports a diagnostic: ``severity``, ``message``, and optionally
        ``source``, ``span`` and ``code``."""

class Stash:
    """The plugin's directory for files it makes during the build."""

    @property
    def dir(self) -> str | None:
        """The directory, or None if the session has none."""

    def write(self, path: str, data: bytes) -> dict[str, str]:
        """Writes ``data`` to ``path`` (relative, inside the stash) and
        returns the file content naming it: ``{"stash": path}``."""

    def read(self, file: dict[str, Any]) -> bytes:
        """The bytes of a file entry's ``content``."""

class NativePlugin:
    def __init__(
        self,
        name: str,
        version: str,
        max_concurrency: int | None = 1,
        config_files: list[str] = ...,
    ) -> None: ...
    def set_parse(
        self,
        extensions: list[str],
        func: Callable[..., Any],
        builtins: dict[str, Any] | None = None,
    ) -> None: ...
    def set_render(
        self,
        formats: list[str | dict[str, Any]],
        func: Callable[..., Any],
        reads: list[dict[str, Any]] = ...,
        writes: list[dict[str, Any]] = ...,
        draws: list[str] = ...,
    ) -> None: ...
    def add_draw(self, kind: str, markups: list[str], func: Callable[..., Any]) -> None: ...
    def add_hook(self, decl: dict[str, Any], func: Callable[..., Any]) -> None: ...
    def add_command(
        self, name: str, summary: str, func: Callable[..., int], each: bool = ...
    ) -> None: ...
    def set_defines(self, defines: dict[str, Any]) -> None: ...
    def capabilities(self) -> dict[str, Any]: ...

PAGES_SHAPE: Any
FILES_SHAPE: Any

def check_data(item: dict[str, Any]) -> None:
    """Raises ``ValueError`` if the data item (in wire form) is malformed."""

def check_hook(decl: dict[str, Any]) -> None:
    """Raises ``ValueError``, naming the hook, if the declaration lacks
    ``reads`` or ``writes`` or is malformed."""

def serve(plugin: NativePlugin) -> None: ...
def main(plugin: NativePlugin, args: list[str]) -> int: ...
def command_over_pipe(
    argv: list[str], name: str, args: list[str], cwd: str
) -> tuple[int, int | None, bytes, bytes]: ...
def call(
    plugin: NativePlugin,
    method: str,
    params: dict[str, Any] | None = None,
    site: dict[str, Any] | None = None,
    settings: Any = None,
    config: dict[str, str] | None = None,
    project: dict[str, Any] | None = None,
    collections: dict[str, Any] | None = None,
    stash: str | None = None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]: ...
def run(
    plugin: NativePlugin,
    documents: list[dict[str, Any]],
    site: dict[str, Any] | None = None,
    settings: Any = None,
    config: dict[str, str] | None = None,
    project: dict[str, Any] | None = None,
    stash: str | None = None,
) -> tuple[dict[str, Any], list[dict[str, Any]]]: ...

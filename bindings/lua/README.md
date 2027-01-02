# lsdocs-plugin for Lua

Write [lsdocs] plugins in Lua 5.4 or LuaJIT. A plugin is a set of Lua
functions handling parse and render requests and hooks; the protocol
(framing, handshake, cancellation, shutdown) runs in Rust, bound with
[mlua].

```lua
local lsdocs = require("lsdocs_plugin")

local plugin = lsdocs.plugin("shout", "0.1.0")

plugin:hook({
  id = "shout",
  scope = lsdocs.Scope.DOCUMENT,
  stage = lsdocs.Stage.LAYOUT,
  reads = { lsdocs.Node.TEXT },
  writes = { lsdocs.Node.TEXT },
}, function(params, ctx)
  local doc = params.document
  for _, node in ipairs(doc.children) do
    if node.type == "text" then
      node.value = node.value:upper()
    end
  end
  ctx:info("shouted " .. doc.source)
  return doc -- shorthand for { document = doc }
end)

os.exit(plugin:main())
```

The project config runs it like any plugin: `command = ["lua", "shout.lua"]`.

`plugin:main()` is the program's command line over `arg`, and returns the
exit code: no arguments (or `run-plugin`) serves the plugin, `--version`
prints its version and the protocol's, `--help` lists its commands. A
command is a command-line tool the plugin offers, run as
`lsdocs <name> [args...]` in a project that uses the plugin, or as
`lua shout.lua <name> [args...]` anywhere:

```lua
plugin:command("count", "Count the arguments", function(args, cwd, ctx)
  print(#args)
  return 0 -- the exit code (nil is 0)
end)
```

Its handler gets the arguments untouched, the user's working directory and
the context, may read stdin and print to stdout, and returns the exit code.

If the command is about the plugin's own part of a project, such as the
fonts of its output, pass `{ each = true }` last. lsdocs then runs it for each of
several plugins that offer it and say so; else a second one is an error.

- `lsdocs_plugin.plugin(name, version, options)`: `options.config_files`
  lists the settings files the plugin reads, relative to `.config/`, with
  `{name}` for its name in the project config
  (`"lsdocs/{name}/settings.toml"`).
- Hooks: `plugin:hook({ id=, scope=, stage=, priority=, reads=, writes= },
  f)`. `scope` is `lsdocs.Scope.DOCUMENT` or `.PROJECT`, `stage` one of
  `lsdocs.Stage.GENERATE`, `.DRAFT`, `.EDIT`, `.LAYOUT`, `.INDEX`, `.AUDIT`,
  and `priority` (optional, default 500) a number from 0 to 999 or one of
  `lsdocs.Priority.FIRST`, `.EARLY`, `.NORMAL`, `.LATE`, `.LAST`.
  `reads` and `writes` are required (`{}` for nothing) and list
  `lsdocs.Node.SECTION` (one member per core node kind),
  `lsdocs.custom(kind)`, `lsdocs.directive(name)`, `lsdocs.role(name)`
  (`"py:*"` for a domain), `lsdocs.metadata(key)`,
  `lsdocs.Collection(name, shape)`, `lsdocs.ALL_NODES` and
  `lsdocs.DOCUMENTS`; a document hook that writes a node kind is a rewrite
  hook. Bad names, and a hook without `reads` or `writes`, raise a Lua
  error. `f(params, ctx)` gets `{ hook, document }` (a project hook only
  `{ hook }`). A document hook that writes no node kind returns `{ metadata,
  entries }` (`lsdocs.null` removes a metadata key; returning a document is
  an error); one that writes a node kind returns the document, alone or
  under `document`; a project hook returns `{ entries, documents }`. Any
  may add `diagnostics` and `dependencies`. A node's `span` is a byte
  range in the document's file, or with a `source`, in the file of that
  index (from 0) in the document's `sources`; only add to the end of that
  list. A `code_block` may have `children`, its `value` again as inline
  nodes with links in it: a hook that changes `value` changes them too, or
  removes them, and one that changes text in general leaves both alone.
  `entries` maps each collection
  the hook writes to a list of values; `ctx:entries(handle)` reads one it
  declares in `reads` (`{ from, source, value }` each), and
  `ctx:is_unread(handle)` says whether nobody reads one it writes. Files
  go into the site as entries of `lsdocs.FILES` (`{ path, content }`,
  `content` being `{ bytes = lsdocs.bytes(s) }` or what
  `ctx.stash:write(path, data)` returns); rendered pages arrive in
  `lsdocs.PAGES`. `plugin:defines({ nodes=, directives=, roles= })`
  declares definitions.
- Formats: a build makes one format or more, and the hooks run for each. A
  hook that lists `lsdocs.FORMAT` in its `reads` has `ctx.format` (`name`,
  `markup`), and one with `formats = { "html" }` runs only for those.
- `plugin:draw(kind, markups, f)`: how a node kind the plugin defines looks in
  these markups. `f` gets `{ node, format, source }` and returns a list of
  strings in that markup and of nodes the renderer draws, such as the
  node's children; `nil` if it does not draw this one; or `{ nodes, files,
  diagnostics, dependencies }`.
- Handlers, each `function(params, ctx)` returning the result:
  `plugin:parse(extensions, f, { directives=, roles= })` (the directives
  and roles the format builds in), `plugin:render(formats, f, { reads=,
  writes=, draws= })` (the collections it reads and writes, and the kinds it
  draws itself; `ctx.drawn_files` are the files of what plugins drew). `params` is the
  request as the protocol schema shapes it. Shorthand results: `parse` may
  return the document alone; `render` a string (taken as `output`, with
  `extension` set to the format).
- `ctx.project` (`root`, `source_dir`, `files`), `ctx.site` (`title`,
  `base_url`), `ctx.settings` (each config
  file mapped to its text; a missing one is `nil`), `ctx.config` (`dir`,
  `name`); `ctx:log(level, message)`, `ctx:debug/info/warn/error(message)`,
  `ctx:progress(message, percentage)`, `ctx:diagnostic(t)`.
- `plugin:capabilities()`, `plugin:serve()` (until the host is done),
  `plugin:main()` (the command line; returns the exit code),
  and for tests `lsdocs_plugin.call(plugin, method, params, options)`,
  which runs one handler in-process as the host would and returns
  `result, events` (`options`: `project`, `site`, `settings`, `config`,
  `stash`, and `collections`, the entries delivered first). Render output
  comes back as a string. `lsdocs_plugin.run(plugin, documents, options)`
  runs every hook, delivering collections between them, and returns
  `{ documents, diagnostics, collections }, events`.

## Values

Values are plain tables. Into Lua, JSON `null` is `nil` (the key is
absent). Out of Lua:

- A table with keys `1..n` is a list, other tables are maps with string
  keys. An empty table is an empty list, except as `metadata` (a map in
  the document tree); `lsdocs_plugin.object(t)` marks a table (or a new
  empty one) as a map.
- `lsdocs_plugin.null` is `null`.
- A number with no fraction is an integer (LuaJIT has no integers, and
  fields such as a heading's `level` must be integers).
- A string that is not UTF-8 is sent as bytes (binary `output`).

## Running

Handlers run one at a time on the thread that called `serve()`. The
events a handler sends (`ctx:log`, ...) reach the host when it returns.

`lsdocs-lua` (`src/bin`) is a `lua` with the module built in (embedded
Lua 5.4), for running Lua plugins without a Lua installed:
`cargo run -p lsdocs-plugin-lua --bin lsdocs-lua -- plugin.lua`.

## Building

`nur test lua` runs the specs (`spec/*_spec.lua`) in an embedded Lua
5.4, and in LuaJIT (on Windows, from an MSVC developer prompt), then the
toc port test (`examples/transform_toc.lua` must build the same site as
the Rust `transform-toc`; it needs an `lsdocs` binary, LSDOCS_BIN, and
skips without; `nur test ports` sets it). The
module for an external Lua builds with `cargo build -p lsdocs-plugin-lua
--release --no-default-features --features lua54,module` (or
`luajit,module`); the library (`liblsdocs_plugin_lua.so`) is installed
as `lsdocs_plugin.so`. On macOS, link with `-C link-arg=-undefined -C
link-arg=dynamic_lookup`. On Windows, the module binds `lua54.dll`
(`lua51.dll` for LuaJIT) by name (mlua's raw-dylib linking): no Lua
library is needed to build it.

## Known limitations

- No async handlers: handlers are plain functions, one at a time.
- Context events reach the host when the handler returns.
- `luarocks install lsdocs-plugin` installs the prebuilt module attached to the
  GitHub release (`lsdocs-plugin-lua/v<version>`) for Lua 5.4 or LuaJIT on Linux
  (glibc) and macOS (x86_64 and aarch64) and Windows (x86_64, a Lua whose
  DLL is `lua54.dll`, or LuaJIT's `lua51.dll`). Elsewhere, or where that
  module does not load, it builds from source with cargo.
  `LSDOCS_PREBUILT=0` always builds from source.

[lsdocs]: https://github.com/lsdocs
[mlua]: https://github.com/mlua-rs/mlua

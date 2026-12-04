# lsdocs-plugin for Lua

Write [lsdocs] plugins in Lua 5.4 or LuaJIT. A plugin is a set of Lua
functions handling parse, transform and render requests; the protocol
(framing, handshake, cancellation, shutdown) runs in Rust, bound with
[mlua].

```lua
local lsdocs = require("lsdocs_plugin")

local plugin = lsdocs.plugin("shout", "0.1.0")

plugin:hook({
  id = "shout",
  scope = lsdocs.Scope.DOCUMENT,
  stage = lsdocs.Stage.DECORATE,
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

plugin:serve()
```

The site config runs it like any plugin: `command = ["lua", "shout.lua"]`.

- `lsdocs_plugin.plugin(name, version, options)`: `options.config_files`
  lists the settings files the plugin reads, relative to `.config/`, with
  `{name}` for its name in the site config
  (`"lsdocs/{name}/settings.toml"`).
- Hooks: `plugin:hook({ id=, scope=, stage=, reads=, writes=, before=,
  after= }, f)`. `scope` is `lsdocs.Scope.DOCUMENT` or `.PROJECT`, `stage`
  one of `lsdocs.Stage.STRUCTURE`, `.RESOLVE`, `.DECORATE`, `.ASSEMBLE`.
  `reads` and `writes` list `lsdocs.Node.SECTION` (one member per core node
  kind), `lsdocs.custom(kind)`, `lsdocs.metadata(key)`, `lsdocs.Export(name)`,
  `lsdocs.DOCUMENTS` and `lsdocs.ANY`; leaving one out means anything, so a
  document hook without `writes` is a rewrite hook. Bad names raise a Lua
  error. `f(params, ctx)` gets `{ hook, document }` (a project hook only
  `{ hook }`). A document hook that writes no node kind returns `{ metadata,
  exports }` (`lsdocs.null` removes a metadata key; returning a document is
  an error); one that writes a node kind or `ANY` returns the document,
  alone or under `document`; a project hook returns `{ exports, documents,
  files }`. Any may add `diagnostics` and `dependencies`. `ctx:export(handle)`
  reads an export the hook declares in `reads`, as delivered.
  `plugin:defines({ nodes=, directives=, roles= })` declares definitions.
- Handlers, each `function(params, ctx)` returning the result:
  `plugin:parse(extensions, f)`, `plugin:render(formats, f)`. `params` is the
  request as the protocol schema shapes it. Shorthand results: `parse` may
  return the document alone; `render` a string (taken as `output`, with
  `extension` set to the format). The older `plugin:read(f)`,
  `plugin:transform(nodes, f)` and `plugin:render_all(f)` (a list of files)
  still work but are deprecated: declare hooks instead.
- `ctx.project` (`root`, `source_dir`, `files`), `ctx.site` (`title`,
  `base_url`), `ctx.settings` (each config
  file mapped to its text; a missing one is `nil`), `ctx.config` (`dir`,
  `name`); `ctx:log(level, message)`, `ctx:debug/info/warn/error(message)`,
  `ctx:progress(message, percentage)`, `ctx:diagnostic(t)`.
- `plugin:capabilities()`, `plugin:serve()` (until the host is done),
  and for tests `lsdocs_plugin.call(plugin, method, params, options)`,
  which runs one handler in-process as the host would and returns
  `result, events` (`options`: `project`, `site`, `settings`, `config`). Render
  output comes back as a string.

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
the Rust `transform-toc`; it needs an `lsdocs` binary, LSDOCS_BIN). The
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
- No syntax declarations or generated documents (as for Python and
  Node.js).
- `luarocks install lsdocs-plugin` installs the prebuilt module attached to the
  GitHub release (`lsdocs-plugin-lua/v<version>`) for Lua 5.4 or LuaJIT on Linux
  (glibc) and macOS (x86_64 and aarch64) and Windows (x86_64, a Lua whose
  DLL is `lua54.dll`, or LuaJIT's `lua51.dll`). Elsewhere, or where that
  module does not load, it builds from source with cargo.
  `LSDOCS_PREBUILT=0` always builds from source.

[lsdocs]: https://github.com/lsdocs
[mlua]: https://github.com/mlua-rs/mlua

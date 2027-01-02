# lsdocs-plugin-sdk

Part of [lsdocs](https://github.com/lsdocs), a documentation processor
built on an LSP-style protocol, whose parsers, hooks and renderers are
plugins.

The SDKs for writing lsdocs plugins:

| Path | What |
|---|---|
| `crates/plugin-sdk` | `lsdocs-plugin-sdk`: the Rust SDK (`Parser`, `Renderer`, hooks with typed collections, `#[derive(Shape)]`, the stash, commands, `Plugin`, `Context`, `serve()`, `main()` (the program's command line: `run-plugin`, its commands, `--version`, `--help`), settings from `.config/`, testing helpers; with the feature `fonts`, what renderers share for fonts). |
| `crates/rpc` | `lsdocs-rpc`: msgpack-rpc envelope, framing, `Peer` / `Router` / `Connection`, transports (stdio, named pipe / unix socket), stdout protection. |
| `crates/plugin-sdk-bindings` | `lsdocs-plugin-sdk-bindings`: value-based handlers turned into an SDK `Plugin`, shared by the bindings. |
| `bindings/python` | `lsdocs-plugin` for Python (pyo3 extension + package `lsdocs_plugin`). |
| `bindings/node` | `@lsdocs/plugin` for Node.js (napi-rs addon + `index.js`, `index.d.ts`). |
| `bindings/lua` | `lsdocs-plugin` for Lua 5.4 and LuaJIT (mlua module `lsdocs_plugin`). |

All protocol behavior lives in Rust; the bindings convert values and
adapt idioms.

## Known limitations

- Node.js and Lua: context events (logs, progress, diagnostics) reach the host
  when the handler finishes, not as they happen.
- Python and Node.js types (`_native.pyi`, `index.d.ts`) are written by
  hand, not generated from the protocol's schemas.
- Free-threaded Python builds have never been tried.
- `testing::run` (and the bindings' `run`) skips `index` and `audit` hooks (there
  are no rendered pages), ignores `before` / `after`, and does not check
  entries against shapes or make stash paths absolute, as the host does.
- Lua: handlers are plain functions, one at a time (no async handlers);
  an empty table is sent as an empty list except as `metadata` (see
  `bindings/lua/README.md`).

## TODO

- [ ] Node.js and Lua: send context events as they happen.
- [ ] Python, Node.js and Lua: declare an output prefix
      (`Plugin::output_prefix` in Rust). Their `site` already follows
      `initialized`.
- [ ] Lua: async handlers (coroutines), so handlers can overlap.
- [ ] `TypedDict`s (Python) and `.d.ts` types (Node.js) generated from
      lsdocs-protocol's `schema/`, and type-checked against its fixtures.
- [ ] The binding packages declare their protocol version (now a string)
      in their package metadata.
- [ ] Free-threaded Python builds; consider a higher default
      `max_concurrency` there.

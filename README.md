# lsdocs-plugin-sdk

Part of [lsdocs](https://github.com/lsdocs), a documentation processor
built on an LSP-style protocol, whose parsers, transformers and renderers
are plugins.

The SDKs for writing lsdocs plugins:

| Path | What |
|---|---|
| `crates/plugin-sdk` | `lsdocs-plugin-sdk`: the Rust SDK (`Parser`, `Renderer`, hooks with typed exports, `Plugin`, `Context`, `serve()`, settings from `.config/`, testing helpers; the deprecated transform API in `legacy`). |
| `crates/rpc` | `lsdocs-rpc`: msgpack-rpc envelope, framing, `Peer` / `Router` / `Connection`, transports (stdio, named pipe / unix socket), stdout protection. |
| `crates/plugin-sdk-bindings` | `lsdocs-plugin-sdk-bindings`: value-based handlers turned into an SDK `Plugin`, shared by the bindings. |
| `bindings/python` | `lsdocs-plugin` for Python (pyo3 extension + package `lsdocs_plugin`). |
| `bindings/node` | `@lsdocs/plugin` for Node.js (napi-rs addon + `index.js`, `index.d.ts`). |
| `bindings/lua` | `lsdocs-plugin` for Lua 5.4 and LuaJIT (mlua module `lsdocs_plugin`). |

All protocol behavior lives in Rust; the bindings convert values and
adapt idioms.

## Known limitations

- The Python, Node.js and Lua SDKs cannot declare syntax extensions
  (directives and roles); `Plugin::syntax` is Rust only.
- The Python, Node.js and Lua SDKs cannot generate documents.
- Node.js and Lua: context events (logs, progress, diagnostics) reach the host
  when the handler finishes, not as they happen.
- Python and Node.js types (`TypedDict`s in `_native.pyi`, `index.d.ts`)
  are written by hand, not generated from the protocol's schemas.
- Free-threaded Python builds have never been tried.
- Rust `legacy`: the `files` hook (from `Renderer::render_all` or
  `OutputFiles`) passes the renderer's first format as `format` (without
  a renderer, the first page's extension, else `html`), since the
  `pages` export does not carry one.
- `testing::run_hooks` skips `assemble` hooks (there are no rendered
  pages) and drops project hooks' diagnostics.
- Lua: handlers are plain functions, one at a time (no async handlers);
  an empty table is sent as an empty list except as `metadata` (see
  `bindings/lua/README.md`).

## TODO

- [ ] Syntax declarations from Python, Node.js and Lua plugins.
- [ ] Generated documents (`parse/transform/all`) from Python, Node.js and
      Lua plugins (only the Rust SDK has `Transformer::conclude`).
- [ ] Remove the Rust `legacy` module (and the bindings' transform API)
      once no first-party plugin uses it.
- [ ] Node.js and Lua: send context events as they happen.
- [ ] Lua: async handlers (coroutines), so handlers can overlap.
- [ ] `TypedDict`s (Python) and `.d.ts` types (Node.js) generated from
      lsdocs-protocol's `schema/`, and type-checked against its fixtures.
- [ ] The binding packages declare their protocol version (now a string)
      in their package metadata.
- [ ] Free-threaded Python builds; consider a higher default
      `max_concurrency` there.

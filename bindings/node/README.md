# @lsdocs/plugin

Write [lsdocs](../../../ROADMAP.md) plugins in JavaScript or TypeScript.

```js
const { definePlugin, Node, Scope, Stage } = require('@lsdocs/plugin')

const plugin = definePlugin({ name: 'shout', version: '0.1.0' })

plugin.hook(
  { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [Node.TEXT] },
  (params) => {
    for (const node of params.document.children) {
      if (node.type === 'text') node.value = node.value.toUpperCase()
    }
    return params.document
  },
)

if (require.main === module) plugin.serve()
```

Use it from `lsdocs.toml`:

```toml
[[plugins]]
name = "shout"
runtime = "node"
entry = "shout.js"
```

A hook declares what it reads and writes (`Node` kinds, `custom(kind)`,
`metadata(key)`, `new Export(name)`, `DOCUMENTS`, `ANY`); leaving `reads` or
`writes` out means anything. A document hook that writes no node kind returns
`{ metadata, exports }` (returning a document is an error, and a type error
in TypeScript); one that writes a node kind, `ANY` or nothing declared
returns the document; a project hook returns `{ exports, documents, files }`.
`ctx.export(handle)` reads an export the hook declares in `reads`;
`plugin.defines({ nodes, directives, roles })` declares definitions. Bad
names throw `TypeError`. The older `read`, `transform` and `renderAll`
definitions still work but are deprecated.

Handlers may be `async`. Types for params, results and document nodes are in
`index.d.ts`. `@lsdocs/plugin/testing` runs handlers in-process for unit
tests. `examples/transform-toc.js` is a full plugin: a port of the
first-party table-of-contents transformer, type-checked against the types.

Context events (`ctx.log`, `ctx.progress`, `ctx.diagnostic`) reach the host
when the handler finishes.

## Development

```sh
nur test node   # from the repository root: builds the addon, type-checks, runs node --test
nur gen node    # regenerates native.js / native.d.ts after changing the Rust API
```

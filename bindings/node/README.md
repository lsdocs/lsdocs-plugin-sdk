# @lsdocs/plugin

Write [lsdocs](https://lsdocs.github.io) plugins in JavaScript or TypeScript.

```js
const { definePlugin, Node, Scope, Stage } = require('@lsdocs/plugin')

const plugin = definePlugin({ name: 'shout', version: '0.1.0' })

plugin.hook(
  { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [Node.TEXT], writes: [Node.TEXT] },
  (params) => {
    for (const node of params.document.children) {
      if (node.type === 'text') node.value = node.value.toUpperCase()
    }
    return params.document
  },
)

if (require.main === module) plugin.main()
```

Use it from `lsdocs.toml` with the command that starts it (or
`["npx", "lsdocs-shout"]` for a published package's bin):

```toml
[[plugins]]
name = "shout"
command = ["node", "shout.js"]
```

`plugin.main()` is the program's command line: no arguments (or
`run-plugin`) serves the plugin, `--version` prints its version and the
protocol's, `--help` lists its commands. A command is a command-line tool
the plugin offers, run as `lsdocs <name> [args...]` in a project that uses
the plugin, or as `node shout.js <name> [args...]` anywhere:

```js
const fs = require('node:fs')
const path = require('node:path')

plugin.command('count', 'Count the words in the files given', (args, cwd, ctx) => {
  for (const name of args) {
    console.log(name, fs.readFileSync(path.resolve(cwd, name), 'utf8').split(/\s+/).length)
  }
  return 0 // the exit code
})
```

Its handler gets the arguments untouched, the user's working directory
(resolve paths against it: under lsdocs the plugin runs in the project's
directory) and
the context, may read stdin and write to stdout, and returns the exit code.

If the command is about the plugin's own part of a project, such as the
fonts of its output, pass `{ each: true }` last. lsdocs then runs it for each of
several plugins that offer it and say so; else a second one is an error.

A hook declares what it reads and writes, always (`[]` for nothing): `Node`
kinds, `custom(kind)`, `directive(name)`, `role(name)` (`role('py:*')` for a
domain), `metadata(key)`, `new Collection(name, shape)`, `ALL_NODES` and
`DOCUMENTS`; data items as plain objects (`{ node: 'heading' }`) work too.
A document hook that writes no node kind returns `{ metadata, entries }`
(returning a document is an error, and a type error in TypeScript); one
that writes a node kind returns the document; a project hook returns
`{ entries, documents }`. `entries` maps each collection the hook writes
to a list of values; `ctx.entries(handle)` reads one it declares in
`reads` (`{ from, source, value }` each, stamped by the host), and
`ctx.isUnread(handle)` says whether nobody reads one it writes. Files go
into the site as entries of `FILES` (`{ path, content }`, `content` being
`{ bytes }` or what `ctx.stash.write(path, data)` returns); rendered pages
arrive in `PAGES`. A renderer declares the collections it reads and writes
(`render: { formats, reads, writes, handler }`), a parser the directives
and roles its format builds in (`parse: { extensions, directives, roles,
handler }`). `plugin.defines({ nodes, directives, roles })` declares
definitions. Bad names, and a hook without `reads` or `writes`, throw
`TypeError`.

A build makes one format or more, and the hooks run for each. A hook that
lists `FORMAT` in its `reads` has `ctx.format` (`{ name, markup }`), and one
with `formats: ['html']` runs only for those. `plugin.draw({ kind: 'button',
markups: ['html'] }, handler)` says how a node kind the plugin defines looks:
the handler returns an array of strings in that markup and of nodes the
renderer draws, such as the node's children.

Handlers may be `async`. Types for params, results and document nodes are in
`index.d.ts`. `@lsdocs/plugin/testing` runs handlers in-process for unit
tests (`collections` and `stash` in the options deliver entries and set the
stash), `testing.run(plugin, documents)` runs every hook, delivering
collections between them, and `testing.runCommand(argv, name, args)` runs a
command in a plugin program as the host does. `examples/transform-toc.js` is a full plugin: a port of the
first-party table-of-contents transformer, type-checked against the types.

Context events (`ctx.log`, `ctx.progress`, `ctx.diagnostic`) reach the host
when the handler finishes.

## Development

```sh
nur test node   # from the repository root: builds the addon, type-checks, runs node --test
nur gen node    # regenerates native.js / native.d.ts after changing the Rust API
```

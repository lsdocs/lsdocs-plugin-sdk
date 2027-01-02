'use strict'

/**
 * Write lsdocs plugins in JavaScript or TypeScript.
 *
 *     const { definePlugin, Node, Scope, Stage } = require('@lsdocs/plugin')
 *
 *     const plugin = definePlugin({ name: 'shout', version: '0.1.0' })
 *
 *     plugin.hook(
 *       { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [Node.TEXT], writes: [Node.TEXT] },
 *       (params, ctx) => {
 *         for (const node of params.document.children) {
 *           if (node.type === 'text') node.value = node.value.toUpperCase()
 *         }
 *         return params.document
 *       },
 *     )
 *
 *     if (require.main === module) plugin.main()
 *
 * A hook declares what it reads and writes, always (`[]` for nothing). Its
 * handler gets `{ hook, document }` (a project hook only `{ hook }`) and a
 * context, and returns its result, or a Promise of it: a document hook
 * that writes no node kind returns `{ metadata, entries }` (a `null`
 * metadata value removes the key; returning a document is an error); one
 * that writes a node kind returns the changed document, alone or under
 * `document`; a project hook returns `{ entries, documents }`. Any of them
 * may add `diagnostics` and `dependencies`. `entries` maps each
 * `Collection` the hook writes to a list of values; `ctx.entries(handle)`
 * reads one it declares in `reads` (`{ from, source, value }` each). A
 * plugin writes a file into the site with an entry in `FILES` whose
 * `content` is `{ bytes }` or a file it wrote to its stash
 * (`ctx.stash.write(path, data)`).
 *
 * A build makes one format or more (HTML, PDF, ...), and the hooks run for
 * each of them. What a hook does is the same for all unless it reads
 * `FORMAT`: `ctx.format` is then the one it runs for, `{ name, markup }`. A
 * hook with `formats: ['html']` runs only for those.
 *
 * Shorthand results: `parse` may return just the document, `render` a string
 * or bytes (taken as `output`). The protocol itself is handled in Rust.
 */

const native = require('./native.js')

const LEVELS = new Set(['error', 'warn', 'info', 'debug', 'trace'])

/** Builds the context passed to handlers; events are recorded in `events`. */
function makeContext(input, events) {
  const { project, site, settings, config, collections, unread = [], stash, format, drawnFiles = [] } = input
  return {
    project,
    site,
    settings,
    config,
    stash: makeStash(stash ?? null),
    drawnFiles,
    get format() {
      if (format) return format
      throw new Error('the hook does not declare that it reads the format (FORMAT in its `reads`)')
    },
    log(level, message) {
      if (!LEVELS.has(level)) {
        throw new Error(`unknown log level ${JSON.stringify(level)}`)
      }
      events.push({ kind: 'log', level, message: String(message) })
    },
    debug(message) {
      this.log('debug', message)
    },
    info(message) {
      this.log('info', message)
    },
    warn(message) {
      this.log('warn', message)
    },
    progress(message, percentage) {
      const event = { kind: 'progress', message: String(message) }
      if (percentage !== undefined && percentage !== null) event.percentage = percentage
      events.push(event)
    },
    diagnostic(diagnostic) {
      events.push({ kind: 'diagnostics', diagnostics: [diagnostic] })
    },
    entries(handle) {
      const name = collectionName(handle)
      const { values = {}, unavailable = {} } = collections || {}
      if (Object.hasOwn(values, name)) return values[name]
      if (Object.hasOwn(unavailable, name)) throw new Error(unavailable[name])
      throw new Error(`the collection \`${name}\` is not declared in the hook's reads`)
    },
    isUnread(handle) {
      return unread.includes(collectionName(handle))
    },
  }
}

/** The name of a collection given as a `Collection` or a string. */
function collectionName(handle) {
  const name = typeof handle === 'string' ? handle : handle?.collection?.name
  if (typeof name !== 'string') throw new TypeError('expected a Collection or a collection name')
  return name
}

/** The plugin's stash (its directory for files it makes), for the context. */
function makeStash(dir) {
  return Object.freeze({
    dir,
    write(path, data) {
      if (dir === null) throw new Error('this session has no stash directory')
      const bytes = typeof data === 'string' ? Buffer.from(data) : Buffer.from(data)
      return JSON.parse(native.stashWrite(dir, path, bytes))
    },
    read(file) {
      return native.stashRead(dir ?? undefined, toJson(file))
    },
  })
}

/** JSON with bytes (Buffer, Uint8Array) as arrays of byte values. */
function toJson(value) {
  return JSON.stringify(value, (_key, v) => {
    if (v instanceof Uint8Array) return Array.from(v)
    if (v && v.type === 'Buffer' && Array.isArray(v.data)) return v.data
    return v
  })
}

/** Adapts a user handler to the native `(json) => Promise<json>` shape. */
function wrap(handler) {
  if (typeof handler !== 'function') {
    throw new TypeError('handler must be a function')
  }
  return async (input) => {
    const parsed = JSON.parse(input)
    const events = []
    try {
      const result = await handler(parsed.params, makeContext(parsed, events))
      return toJson({ result: result === undefined ? null : result, events })
    } catch (err) {
      const error = err instanceof Error ? err.stack || String(err) : String(err)
      return toJson({ error, events })
    }
  }
}

/** Accepts `fn` or `{ handler: fn, ...settings }`. */
function split(spec, what) {
  if (typeof spec === 'function') return [spec, {}]
  if (spec && typeof spec.handler === 'function') return [spec.handler, spec]
  throw new TypeError(`${what} must be a function or { handler }`)
}

/** Runs `fn`; an error from the native side (a bad name or declaration) is a TypeError. */
function checked(fn) {
  try {
    return fn()
  } catch (err) {
    if (err instanceof TypeError) throw err
    throw new TypeError(err instanceof Error ? err.message : String(err))
  }
}

/** `Scope.DOCUMENT`, `Scope.PROJECT`: what a hook runs on. */
const Scope = Object.freeze({ DOCUMENT: 'document', PROJECT: 'project' })

/** The phase of the build a hook runs in; stages run in this order. */
const Stage = Object.freeze({
  GENERATE: 'generate',
  DRAFT: 'draft',
  EDIT: 'edit',
  LAYOUT: 'layout',
  INDEX: 'index',
  AUDIT: 'audit',
})

/**
 * Named hook priorities: a hook's order within its stage, lower first.
 * Any number from 0 to 999 is allowed; the default is `NORMAL`.
 */
const Priority = Object.freeze({ FIRST: 100, EARLY: 300, NORMAL: 500, LATE: 700, LAST: 900 })

/** One member per core node kind (`Node.SECTION`, `Node.LIST_ITEM`, ...), from the Rust SDK's list. */
const Node = Object.freeze(
  Object.fromEntries(native.nodeKinds().map((kind) => [kind.toUpperCase(), Object.freeze({ node: kind })])),
)

/** A data item, checked by the SDK. */
function item(data) {
  checked(() => native.checkData(JSON.stringify(data)))
  return Object.freeze(data)
}

/** A plugin-defined node kind (`custom:<kind>`). */
function custom(kind) {
  return item({ node: `custom:${kind}` })
}

/** A directive's node (`directive:<name>`), as a parser builds it. */
function directive(name) {
  return item({ directive: name })
}

/** A role's node (`role:<name>`); `"py:*"` stands for every role of the `py` domain. */
function role(name) {
  return item({ role: name })
}

/** A document metadata key. */
function metadata(key) {
  return item({ metadata: key })
}

/**
 * A named collection: entries hooks write for others to read, each fitting
 * `shape` (the protocol's shape as JSON: `'string'`, `{ list: 'integer' }`,
 * `{ record: { title: 'string', n: { optional: 'integer' } } }`, ...). A
 * writer declares the shape it writes and a reader the shape it reads; the
 * host checks that they fit. Read it with `ctx.entries(handle)`.
 */
class Collection {
  constructor(name, shape = 'any') {
    this.collection = Object.freeze({ name, shape })
    checked(() => native.checkData(JSON.stringify(this)))
    Object.freeze(this)
  }
}

/** Every node kind: as a write, the hook may change any node. */
const ALL_NODES = Object.freeze({ node: '*' })
/** The set of documents itself (a project hook that generates documents). */
const DOCUMENTS = Object.freeze({ documents: Object.freeze({}) })
/** The format the hook runs for (as a read), for `ctx.format`. */
const FORMAT = Object.freeze({ format: Object.freeze({}) })
const shapes = JSON.parse(native.hostShapes())
/** The host's collection of rendered pages: `{ source, path, metadata }`. */
const PAGES = new Collection('pages', shapes.pages)
/** The host's collection of files to write into the site: `{ path, content }`. */
const FILES = new Collection('files', shapes.files)

/** `reads` or `writes`: a list of data items (undefined is left to the SDK to reject). */
function dataList(items, what) {
  if (items === undefined) return undefined
  if (!Array.isArray(items) || items.some((item) => item === null || typeof item !== 'object')) {
    throw new TypeError(
      `${what} is a list of Node kinds, custom(), directive(), role(), metadata(), Collection, ALL_NODES, DOCUMENTS and FORMAT`,
    )
  }
  return items.map((item) => ({ ...item }))
}

class Plugin {
  constructor(definition) {
    const { name, version = '0.0.0', maxConcurrency = 1, configFiles = [] } = definition
    if (typeof name !== 'string' || !name) throw new TypeError('name is required')
    this.name = name
    this.version = version
    this.native = new native.NativePlugin(name, version, maxConcurrency, configFiles)

    if (definition.parse) {
      const [handler, { extensions, directives = [], roles = [] }] = split(definition.parse, 'parse')
      if (!Array.isArray(extensions)) throw new TypeError('parse.extensions is required')
      const builtins = JSON.stringify({ directives, roles })
      checked(() => this.native.setParse(extensions, wrap(handler), builtins))
    }
    for (const removed of ['read', 'transform', 'renderAll']) {
      if (definition[removed] !== undefined) {
        throw new TypeError(`${removed} was removed: declare a hook with plugin.hook`)
      }
    }
    if (definition.render) {
      const [handler, { formats, reads = [], writes = [], draws = [] }] = split(definition.render, 'render')
      if (!Array.isArray(formats)) throw new TypeError('render.formats is required')
      const [r, w] = [JSON.stringify(dataList(reads, 'reads')), JSON.stringify(dataList(writes, 'writes'))]
      checked(() => this.native.setRender(JSON.stringify(formats), wrap(handler), r, w, draws))
    }
  }

  /**
   * Declares a hook: `id` is unique within the plugin. `reads` and `writes`
   * list what it reads and writes (`Node` kinds, `custom()`, `directive()`,
   * `role()`, `metadata()`, `Collection`s, `ALL_NODES`, `DOCUMENTS`, `FORMAT`); both
   * are required (`[]` for nothing). A document hook that writes a node
   * kind is a rewrite hook. A document hook is only sent documents
   * containing a node kind it reads. See index.d.ts for what the handler
   * gets and returns.
   */
  hook(spec, handler) {
    if (spec === null || typeof spec !== 'object') throw new TypeError('hook needs { id, scope, stage }')
    const { id, scope, stage, priority, reads, writes, formats, before, after } = spec
    const decl = {
      id,
      scope,
      stage,
      priority,
      reads: dataList(reads, 'reads'),
      writes: dataList(writes, 'writes'),
      formats,
      // Passed on so the SDK refuses them with a message: removed in 1.0-rc.5.
      before,
      after,
    }
    const wrapped = wrap(handler)
    checked(() => this.native.addHook(JSON.stringify(decl), wrapped))
    return this
  }

  /**
   * Declares what the plugin defines: node kinds (`"custom:<kind>"`, or
   * `{ name, override }`), block directives and inline roles (shaped like
   * the protocol's `DirectiveSyntax` and `RoleSyntax`, plus `override`).
   */
  defines({ nodes = [], directives = [], roles = [] } = {}) {
    const defines = {
      nodes: nodes.map((n) => (typeof n === 'string' ? { name: n } : n)),
      directives,
      roles,
    }
    checked(() => this.native.setDefines(JSON.stringify(defines)))
    return this
  }

  /**
   * Says how `custom:<kind>`, which the plugin defines (see `defines`),
   * looks in `markups` (`'html'`, `'latex'`, `'typst'`), for every renderer
   * that writes one of them. The handler gets `{ node, format, source }` and
   * returns what stands for the node: an array of strings in that markup,
   * and of nodes that the renderer draws, usually the node's children. It
   * returns nothing if it does not draw this one, or `{ nodes, files,
   * diagnostics, dependencies }` to add the files that the nodes name and
   * the files it read.
   *
   *     plugin.draw({ kind: 'keys', markups: ['html'] }, ({ node }) => [
   *       '<kbd>', ...(node.children ?? []), '</kbd>',
   *     ])
   */
  draw({ kind, markups }, handler) {
    const wrapped = wrap(handler)
    checked(() => this.native.addDraw(kind, markups, wrapped))
    return this
  }

  /**
   * Declares a command, a command-line tool the plugin offers: run as
   * `lsdocs <name> [args...]` in a project that uses the plugin, or as
   * `<program> <name> [args...]` (see `main`). `name` is lowercase letters,
   * digits and `-`, starting with a letter; `summary` is one line. The
   * handler gets the arguments after the name (untouched), the user's
   * working directory and a context, may read stdin and write to stdout,
   * and returns the exit code (or a Promise of it; undefined is 0). A
   * thrown error is printed to stderr and exits 1.
   *
   * `each` is for a command about the plugin's own part of a project, such
   * as the fonts of its output: if more than one plugin offers the command
   * and all of them set it, lsdocs runs it for each of them.
   */
  command(name, summary, handler, { each = false } = {}) {
    if (typeof handler !== 'function') throw new TypeError('handler must be a function')
    const wrapped = wrap(async (params, ctx) => {
      const code = await handler(params.args, params.cwd, ctx)
      return code === undefined || code === null ? 0 : code
    })
    checked(() => this.native.addCommand(name, summary, wrapped, each))
    return this
  }

  /** The capabilities reported to the host. */
  get capabilities() {
    return JSON.parse(this.native.capabilities())
  }

  /**
   * Runs the plugin until the host is done with it, over stdin/stdout or the
   * pipe in `LSDOCS_PIPE`. Over stdin/stdout, writes to stdout (including
   * `console.log`) go to stderr from here on so they cannot corrupt the
   * protocol stream; over the pipe, stdout stays the user's (for commands).
   */
  serve() {
    if (process.env.LSDOCS_PIPE === undefined) {
      process.stdout.write = process.stderr.write.bind(process.stderr)
    }
    return native.serve(this.native)
  }

  /**
   * The program's command line, over `process.argv.slice(2)`: `run-plugin`
   * (or no arguments) serves (see `serve`); a command's name runs it
   * standalone (no project, default settings); `--version` prints the
   * version and the protocol version; `--help` lists these and the
   * commands; anything else is a usage error (exit 2). Sets
   * `process.exitCode`; the returned Promise resolves when it is done.
   */
  async main() {
    const args = process.argv.slice(2)
    if (args.length === 0 || (args.length === 1 && args[0] === 'run-plugin')) {
      await this.serve()
      return
    }
    const code = await native.main(this.native, args)
    process.exitCode = code >= 0 && code <= 255 ? code : 1
  }
}

/** Defines a plugin. */
function definePlugin(definition) {
  return new Plugin(definition)
}

module.exports = {
  definePlugin,
  Plugin,
  Scope,
  Stage,
  Priority,
  Node,
  custom,
  directive,
  role,
  metadata,
  Collection,
  ALL_NODES,
  DOCUMENTS,
  FORMAT,
  PAGES,
  FILES,
  PROTOCOL_VERSION: native.PROTOCOL_VERSION,
}

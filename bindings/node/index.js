'use strict'

/**
 * Write lsdocs plugins in JavaScript or TypeScript.
 *
 *     const { definePlugin, Node, Scope, Stage } = require('@lsdocs/plugin')
 *
 *     const plugin = definePlugin({ name: 'shout', version: '0.1.0' })
 *
 *     plugin.hook(
 *       { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [Node.TEXT] },
 *       (params, ctx) => {
 *         for (const node of params.document.children) {
 *           if (node.type === 'text') node.value = node.value.toUpperCase()
 *         }
 *         return params.document
 *       },
 *     )
 *
 *     if (require.main === module) plugin.serve()
 *
 * A hook declares what it reads and writes. Its handler gets `{ hook,
 * document }` (a project hook only `{ hook }`) and a context, and returns
 * its result, or a Promise of it: a document hook that writes no node kind
 * (nor `ANY`) returns `{ metadata, exports }` (a `null` metadata value
 * removes the key; returning a document is an error); one that writes a node
 * kind or `ANY` (or leaves `writes` out) returns the changed document, alone
 * or under `document`; a project hook returns `{ exports, documents, files }`.
 * Any of them may add `diagnostics` and `dependencies`. `ctx.export(handle)`
 * reads an export the hook declares in `reads`, as delivered.
 *
 * Shorthand results: `parse` may return just the document, `render` a string
 * or bytes (taken as `output`). The older `read`, `transform` and `renderAll`
 * definitions still work but are deprecated: declare hooks instead. The
 * protocol itself is handled in Rust.
 */

const native = require('./native.js')

const LEVELS = new Set(['error', 'warn', 'info', 'debug', 'trace'])

/** Builds the context passed to handlers; events are recorded in `events`. */
function makeContext(project, site, settings, config, events, exports) {
  return {
    project,
    site,
    settings,
    config,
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
    export(handle) {
      const name = handle && handle.export
      if (typeof name !== 'string') throw new TypeError('expected an Export')
      const { values = {}, unavailable = {} } = exports || {}
      if (Object.hasOwn(values, name)) return values[name]
      if (Object.hasOwn(unavailable, name)) throw new Error(unavailable[name])
      throw new Error(`the export \`${name}\` is not declared in the hook's reads`)
    },
  }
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
    const { params, project, site, settings, config, exports } = JSON.parse(input)
    const events = []
    try {
      const result = await handler(params, makeContext(project, site, settings, config, events, exports))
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
  STRUCTURE: 'structure',
  RESOLVE: 'resolve',
  DECORATE: 'decorate',
  ASSEMBLE: 'assemble',
})

/** One member per core node kind (`Node.SECTION`, `Node.LIST_ITEM`, ...), from the Rust SDK's list. */
const Node = Object.freeze(
  Object.fromEntries(native.nodeKinds().map((kind) => [kind.toUpperCase(), Object.freeze({ node: kind })])),
)

/** A plugin-defined node kind (`custom:<kind>`). */
function custom(kind) {
  const name = `custom:${kind}`
  checked(() => native.checkData('node', name))
  return Object.freeze({ node: name })
}

/** A document metadata key. */
function metadata(key) {
  checked(() => native.checkData('metadata', key))
  return Object.freeze({ metadata: key })
}

/**
 * A named export: what a hook writes for other hooks to read. A document
 * hook writes one value per document, a project hook one value; a hook that
 * reads it gets it with `ctx.export(handle)`.
 */
class Export {
  constructor(name) {
    checked(() => native.checkData('export', name))
    this.export = name
    Object.freeze(this)
  }
}

/** Anything: as a read, every other hook's data; as a write, anything. */
const ANY = Object.freeze({ any: Object.freeze({}) })
/** The set of documents itself (a project hook that generates documents). */
const DOCUMENTS = Object.freeze({ documents: Object.freeze({}) })

/** `reads` or `writes`: a list of the items above, or undefined (anything). */
function dataList(items, what) {
  if (items === undefined) return undefined
  if (!Array.isArray(items) || items.some((item) => item === null || typeof item !== 'object')) {
    throw new TypeError(
      `${what} is a list of Node kinds, custom(), metadata(), Export, DOCUMENTS and ANY`,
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
      const [handler, { extensions }] = split(definition.parse, 'parse')
      if (!Array.isArray(extensions)) throw new TypeError('parse.extensions is required')
      this.native.setParse(extensions, wrap(handler))
    }
    if (definition.read) {
      const [handler] = split(definition.read, 'read')
      this.native.setRead(wrap(handler))
    }
    if (definition.transform) {
      const [handler, { nodes = [] }] = split(definition.transform, 'transform')
      this.native.setApply(nodes, wrap(handler))
    }
    if (definition.render) {
      const [handler, { formats }] = split(definition.render, 'render')
      if (!Array.isArray(formats)) throw new TypeError('render.formats is required')
      this.native.setRender(formats, wrap(handler))
    }
    if (definition.renderAll) {
      if (!definition.render) throw new TypeError('renderAll needs render')
      const [handler] = split(definition.renderAll, 'renderAll')
      this.native.setRenderAll(wrap(handler))
    }
  }

  /**
   * Declares a hook: `id` is unique within the plugin. `reads` and `writes`
   * list what it reads and writes (`Node` kinds, `custom()`, `metadata()`,
   * `Export`s, `DOCUMENTS`, `ANY`); leave one out to mean anything, so a
   * document hook without `writes` is a rewrite hook. A document hook is
   * only sent documents containing a node kind it reads. See index.d.ts for
   * what the handler gets and returns.
   */
  hook(spec, handler) {
    if (spec === null || typeof spec !== 'object') throw new TypeError('hook needs { id, scope, stage }')
    const { id, scope, stage, reads, writes, before, after } = spec
    const decl = {
      id,
      scope,
      stage,
      reads: dataList(reads, 'reads'),
      writes: dataList(writes, 'writes'),
      before: before === undefined ? undefined : [...before],
      after: after === undefined ? undefined : [...after],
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

  /** The capabilities reported to the host. */
  get capabilities() {
    return JSON.parse(this.native.capabilities())
  }

  /**
   * Runs the plugin until the host is done with it, over stdin/stdout or the
   * pipe in `LSDOCS_PIPE`. From here on, writes to stdout (including
   * `console.log`) go to stderr so they cannot corrupt the protocol stream.
   */
  serve() {
    process.stdout.write = process.stderr.write.bind(process.stderr)
    return native.serve(this.native)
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
  Node,
  custom,
  metadata,
  Export,
  ANY,
  DOCUMENTS,
  PROTOCOL_VERSION: native.PROTOCOL_VERSION,
}

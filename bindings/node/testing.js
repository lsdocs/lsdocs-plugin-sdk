'use strict'

/**
 * Run a plugin's handlers in-process, as the host would, for tests:
 *
 *     const testing = require('@lsdocs/plugin/testing')
 *     const { result, events } = await testing.parse(plugin, 'a.txt', 'hello')
 *
 * `result` is normalized to the full protocol shape; `events` lists the log
 * lines, progress and diagnostics the handler sent, each with a `kind`.
 * Render output is returned as a Buffer. `collections` in the options are
 * the entries the host delivers before the call, by collection name (each
 * `{ from, source, value }`, `from` defaulting to `"test"`); `stash` is the
 * session's stash directory. A format is its name or `{ name, markup }`.
 *
 * `run(plugin, documents)` runs every hook, delivering collections between
 * them as the host does.
 */

const native = require('./native.js')

const json = (value) => (value === undefined ? undefined : JSON.stringify(value))

/** JSON with bytes (Buffer, Uint8Array) as arrays of byte values. */
const bytesJson = (value) =>
  value === undefined
    ? undefined
    : JSON.stringify(value, (_key, v) => {
        if (v instanceof Uint8Array) return Array.from(v)
        if (v && v.type === 'Buffer' && Array.isArray(v.data)) return v.data
        return v
      })

async function call(plugin, method, params = null, { project, site, settings, config, collections, stash } = {}) {
  const reply = JSON.parse(
    await native.call(
      plugin.native,
      method,
      bytesJson(params),
      json(site),
      json(settings),
      json(config),
      json(project),
      bytesJson(collections),
      stash,
    ),
  )
  if (method === 'render' && Array.isArray(reply.result?.output)) {
    reply.result.output = Buffer.from(reply.result.output)
  }
  return reply
}

/**
 * Runs every hook of `plugin` over `documents` as the host would: by
 * stage, then priority, then declaration order (`index` and `audit`
 * hooks do not run), delivering each collection
 * to its readers after its writers ran. Resolves to `{ documents,
 * diagnostics, collections, events, entries(name) }`.
 */
async function run(plugin, documents, { project, site, settings, config, stash } = {}) {
  const { result, events } = JSON.parse(
    await native.run(plugin.native, bytesJson(documents), json(site), json(settings), json(config), json(project), stash),
  )
  return { ...result, events, entries: (name) => result.collections[name] ?? [] }
}

const parse = (plugin, source, text, opts) => call(plugin, 'parse', { source, text }, opts)
const render = (plugin, document, format = 'html', opts) => call(plugin, 'render', { document, format }, opts)

/** Has `plugin` draw `nodes`; `result.drawn` has a list of nodes or null for each. */
const draw = (plugin, nodes, format = 'html', { source = 'a.md', ...opts } = {}) =>
  call(plugin, 'draw', { nodes, format, source }, opts)

const hookDocument = (plugin, hook, document, opts) => call(plugin, 'hook/document', { hook, document }, opts)
const hookProject = (plugin, hook, opts) => call(plugin, 'hook/project', { hook }, opts)

/**
 * Runs the command `name` in the plugin program `argv` as the host does:
 * starts it with `LSDOCS_PIPE` set (stdin closed, output captured) and
 * sends `command` over the pipe after `initialize`. Resolves to
 * `{ exitCode, status, stdout, stderr }` (Buffers).
 */
const runCommand = (argv, name, args = [], cwd = '.') => native.commandOverPipe(argv, name, args, cwd)

module.exports = { call, parse, render, draw, hookDocument, hookProject, run, runCommand }

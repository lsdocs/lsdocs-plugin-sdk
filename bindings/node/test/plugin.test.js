'use strict'

// The plugin API, exercised in-process through @lsdocs/plugin/testing.

const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const test = require('node:test')
const assert = require('node:assert/strict')
const {
  definePlugin,
  PROTOCOL_VERSION,
  Scope,
  Stage,
  Node,
  metadata,
  Export,
  custom,
  ANY,
  DOCUMENTS,
} = require('..')
const testing = require('../testing')

const text = (value) => ({ type: 'text', value })
const doc = (...lines) => ({ source: 'a.txt', children: lines.map(text) })

/** A plugin with one rewrite hook `t` (it declares no reads or writes). */
const rewriting = (definition, handler) =>
  definePlugin(definition).hook({ id: 't', scope: Scope.DOCUMENT, stage: Stage.DECORATE }, handler)

function makePlugin() {
  const counts = new Export('counts')
  return definePlugin({
    name: 'sample',
    version: '1.2.3',
    parse: {
      extensions: ['txt'],
      // Bare document shorthand, without `source`.
      handler: (params) => ({ children: params.text.split('\n').map(text) }),
    },
    render: {
      formats: ['txt', 'bin'],
      handler(params, ctx) {
        const joined = params.document.children.map((n) => n.value).join('\n')
        if (params.format === 'bin') {
          return { output: Buffer.concat([Buffer.from(joined), Buffer.from([0, 255])]), extension: 'dat' }
        }
        return `${ctx.site.title}: ${joined}`
      },
    },
  })
    .hook(
      { id: 'count', scope: Scope.DOCUMENT, stage: Stage.STRUCTURE, writes: [counts] },
      (params) => ({ exports: { counts: params.document.children.length } }),
    )
    .hook(
      {
        id: 'shout',
        scope: Scope.DOCUMENT,
        stage: Stage.DECORATE,
        reads: [Node.TEXT, counts],
        writes: [Node.TEXT],
      },
      async (params, ctx) => {
        ctx.info(`shouting with ${JSON.stringify(ctx.export(counts))}`)
        await new Promise((resolve) => setTimeout(resolve, 5))
        for (const node of params.document.children) node.value = node.value.toUpperCase()
        return { document: params.document, diagnostics: [{ severity: 'hint', message: 'shouted' }] }
      },
    )
}

test('capabilities follow the handlers', () => {
  const { hooks, ...rest } = makePlugin().capabilities
  assert.deepEqual(rest, {
    parse: { extensions: ['txt'] },
    render: { formats: ['txt', 'bin'] },
    max_concurrency: 1,
  })
  assert.deepEqual(
    hooks.map((h) => [h.id, h.scope, h.stage]),
    [
      ['count', 'document', 'structure'],
      ['shout', 'document', 'decorate'],
    ],
  )
  assert.ok(hooks[1].reads.some((r) => r.node === 'text'))
  assert.deepEqual(definePlugin({ name: 'empty' }).capabilities, { max_concurrency: 1 })
})

test('initialize', async () => {
  const { result } = await testing.call(makePlugin(), 'initialize')
  assert.equal(result.protocol_version, PROTOCOL_VERSION)
  assert.deepEqual(result.plugin, { name: 'sample', version: '1.2.3' })
})

test('parse shorthand fills in the document', async () => {
  const { result, events } = await testing.parse(makePlugin(), 'notes/a.txt', 'one\ntwo')
  assert.equal(result.document.source, 'notes/a.txt')
  assert.deepEqual(result.document.children, [text('one'), text('two')])
  assert.deepEqual(events, [])
})

test('inspect then async rewrite', async () => {
  const plugin = makePlugin()
  const counted = await testing.hookDocument(plugin, 'count', doc('a', 'b'))
  assert.deepEqual(counted.result, { exports: { counts: 2 } })

  const { result, events } = await testing.hookDocument(plugin, 'shout', doc('a', 'b'), {
    exports: { counts: { 'a.txt': 2 } },
  })
  assert.deepEqual(
    result.document.children.map((n) => n.value),
    ['A', 'B'],
  )
  assert.deepEqual(result.diagnostics, [{ severity: 'hint', message: 'shouted' }])
  assert.deepEqual(events, [{ kind: 'log', level: 'info', message: 'shouting with {"a.txt":2}' }])
})

test('render strings and bytes', async () => {
  const plugin = makePlugin()
  const text = await testing.render(plugin, doc('hi'), 'txt', { site: { title: 'Site' } })
  assert.deepEqual(text.result, { output: Buffer.from('Site: hi'), extension: 'txt' })
  const bin = await testing.render(plugin, doc('hi'), 'bin')
  assert.deepEqual(bin.result, { output: Buffer.from([104, 105, 0, 255]), extension: 'dat' })
})

test('a project hook returns extra files', async () => {
  const pagesExport = new Export('pages')
  const plugin = definePlugin({
    name: 'site',
    render: { formats: ['txt'], handler: () => 'page' },
  }).hook(
    { id: 'files', scope: Scope.PROJECT, stage: Stage.ASSEMBLE, reads: [pagesExport], writes: [] },
    async (_params, ctx) => {
      const paths = ctx.export(pagesExport).map((page) => page.path)
      // Outputs may be strings or bytes.
      return {
        files: [
          { path: 'index.txt', output: paths.join('\n') },
          { path: 'raw.bin', output: new Uint8Array([0, 255]) },
        ],
      }
    },
  )
  assert.ok(plugin.capabilities.hooks.some((h) => h.id === 'files'))
  const pages = [
    { source: 'a.txt', path: 'a.txt' },
    { source: 'b.txt', path: 'b.txt' },
  ]
  const { result } = await testing.hookProject(plugin, 'files', { exports: { pages } })
  assert.deepEqual(result, {
    files: [
      { path: 'index.txt', output: Buffer.from('a.txt\nb.txt') },
      { path: 'raw.bin', output: Buffer.from([0, 255]) },
    ],
  })
  for (const removed of ['read', 'transform', 'renderAll']) {
    assert.throws(() => definePlugin({ name: 'x', [removed]: () => null }), new RegExp(`${removed} was removed`))
  }
})

test('context settings, progress and diagnostics', async () => {
  const plugin = rewriting({ name: 'ctx' }, (params, ctx) => {
    ctx.progress('halfway', 50)
    ctx.diagnostic({ severity: 'warning', message: 'careful', code: 'x' })
    ctx.log('debug', `depth=${ctx.settings.depth} name=${ctx.config.name}`)
    return params.document
  })
  const { events } = await testing.hookDocument(plugin, 't', doc(), {
    settings: { depth: 2 },
    config: { dir: '/c', name: 't' },
  })
  assert.deepEqual(events, [
    { kind: 'progress', message: 'halfway', percentage: 50 },
    { kind: 'diagnostics', diagnostics: [{ severity: 'warning', message: 'careful', code: 'x' }] },
    { kind: 'log', level: 'debug', message: 'depth=2 name=t' },
  ])
})

test('errors carry their stack', async () => {
  const plugin = rewriting({ name: 'broken' }, () => {
    throw new RangeError('no good')
  })
  await assert.rejects(testing.hookDocument(plugin, 't', doc()), (err) => {
    assert.match(err.message, /^RangeError: no good/)
    assert.match(err.message, /plugin\.test\.js/)
    return true
  })
})

test('invalid results are reported', async () => {
  const plugin = rewriting({ name: 'bad' }, () => ({ document: 'not a document' }))
  await assert.rejects(testing.hookDocument(plugin, 't', doc()), /hook `t` returned an invalid document/)
})

test('bad definitions are rejected', () => {
  assert.throws(() => definePlugin({}), /name is required/)
  assert.throws(() => definePlugin({ name: 'x', parse: { handler() {} } }), /parse.extensions is required/)
  assert.throws(() => definePlugin({ name: 'x', render: 5 }), /render must be a function or \{ handler \}/)
})

test('bad log level', async () => {
  const plugin = rewriting({ name: 'bad' }, (_p, ctx) => ctx.log('loud', 'x'))
  await assert.rejects(testing.hookDocument(plugin, 't', doc()), /unknown log level "loud"/)
})

test('config files are read when the session starts', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lsdocs-node-config-'))
  fs.mkdirSync(path.join(dir, 'acme', 't'), { recursive: true })
  fs.writeFileSync(path.join(dir, 'acme', 't', 'settings.toml'), 'depth = 4\n')
  const plugin = rewriting(
    { name: 'cfg', configFiles: ['acme/{name}/settings.toml', 'acme/{name}/x.ini'] },
    (params, ctx) => {
      ctx.log('info', JSON.stringify(ctx.settings))
      return params.document
    },
  )
  const config = { dir, name: 't' }
  const { result } = await testing.call(plugin, 'initialize', {}, { config })
  assert.deepEqual(result.config_files, ['acme/t/settings.toml', 'acme/t/x.ini'])
  const { events } = await testing.hookDocument(plugin, 't', doc(), { config })
  fs.rmSync(dir, { recursive: true, force: true })
  assert.deepEqual(JSON.parse(events[0].message), {
    'acme/t/settings.toml': 'depth = 4\n',
    'acme/t/x.ini': null,
  })
})

// ---- hooks ----

test('a hook declaration is sent', () => {
  const plugin = definePlugin({ name: 'p', version: '0.1.0' })
  plugin.hook(
    {
      id: 'toc',
      scope: Scope.DOCUMENT,
      stage: Stage.DECORATE,
      reads: [Node.SECTION, Node.HEADING],
      writes: [metadata('toc')],
    },
    () => ({ metadata: { toc: [] } }),
  )
  assert.deepEqual(plugin.capabilities.hooks, [
    {
      id: 'toc',
      scope: 'document',
      stage: 'decorate',
      reads: [{ node: 'section' }, { node: 'heading' }],
      writes: [{ metadata: 'toc' }],
    },
  ])
})

test('every kind of data and ordering is declared', () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    {
      id: 'all',
      scope: Scope.PROJECT,
      stage: Stage.ASSEMBLE,
      reads: [custom('mermaid'), new Export('pages'), ANY],
      writes: [DOCUMENTS],
      before: ['q/*'],
      after: ['q/x'],
    },
    () => null,
  )
  plugin.hook({ id: 'open', scope: Scope.DOCUMENT, stage: Stage.STRUCTURE }, () => null)
  const [all, open] = plugin.capabilities.hooks
  assert.deepEqual(all, {
    id: 'all',
    scope: 'project',
    stage: 'assemble',
    reads: [{ node: 'custom:mermaid' }, { export: 'pages' }, { any: {} }],
    writes: [{ documents: {} }],
    before: ['q/*'],
    after: ['q/x'],
  })
  // Left out: reads and writes mean anything.
  assert.deepEqual(open, { id: 'open', scope: 'document', stage: 'structure' })
})

test('node kinds come from the SDK', () => {
  assert.deepEqual({ ...Node.SECTION }, { node: 'section' })
  assert.deepEqual({ ...Node.LIST_ITEM }, { node: 'list_item' })
  assert.deepEqual({ ...Node.OBJECT_TARGET }, { node: 'object_target' })
})

test('bad names are type errors', () => {
  assert.throws(() => metadata(''), TypeError)
  assert.throws(() => new Export('a b'), TypeError)
  assert.throws(() => custom(''), TypeError)
  const plugin = definePlugin({ name: 'p' })
  assert.throws(
    () => plugin.hook({ id: 'x', scope: Scope.DOCUMENT, stage: Stage.DECORATE, reads: ['heading'] }, () => null),
    TypeError,
  )
  assert.throws(() => plugin.hook({ id: 'x', scope: 'galaxy', stage: Stage.DECORATE }, () => null), TypeError)
  assert.throws(() => plugin.hook({ id: 'x', scope: Scope.DOCUMENT, stage: Stage.DECORATE }, 5), TypeError)
})

test('an inspect hook returns metadata and exports', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    {
      id: 'toc',
      scope: Scope.DOCUMENT,
      stage: Stage.DECORATE,
      writes: [metadata('toc'), metadata('old'), new Export('headings')],
    },
    (params) => {
      assert.equal(params.hook, 'toc')
      const n = params.document.children.length
      return { metadata: { toc: [n], old: null }, exports: { headings: n }, dependencies: ['x.txt'] }
    },
  )
  // No node kind written, so it is an inspect hook.
  const { result } = await testing.hookDocument(plugin, 'toc', doc('a', 'b'))
  assert.deepEqual(result.metadata, { toc: [2], old: null })
  assert.deepEqual(result.exports, { headings: 2 })
  assert.deepEqual(result.dependencies, ['x.txt'])
  assert.equal(result.document, undefined)
})

test('an inspect hook cannot return a document', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'toc', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [metadata('toc')] },
    (params) => params.document,
  )
  await assert.rejects(testing.hookDocument(plugin, 'toc', doc('a')), /toc.*cannot return a document/)
})

test('undeclared writes are errors', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'toc', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [metadata('toc')] },
    () => ({ metadata: { other: 1 } }),
  )
  await assert.rejects(testing.hookDocument(plugin, 'toc', doc('a')), /other/)
})

test('a rewrite hook returns the document', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [Node.TEXT] },
    (params) => {
      for (const node of params.document.children) node.value = node.value.toUpperCase()
      return params.document
    },
  )
  // Without `writes` it is a rewrite hook too: anything may be written.
  plugin.hook({ id: 'any', scope: Scope.DOCUMENT, stage: Stage.DECORATE }, async (params) => ({
    document: params.document,
  }))
  const { result } = await testing.hookDocument(plugin, 'shout', doc('a'))
  assert.deepEqual(result.document.children, [text('A')])
  const again = await testing.hookDocument(plugin, 'any', doc('a'))
  assert.deepEqual(again.result.document.children, [text('a')])
})

test('a project hook reads exports through the context', async () => {
  const plugin = definePlugin({ name: 'p' })
  const headings = new Export('headings')
  plugin.hook(
    {
      id: 'tree',
      scope: Scope.PROJECT,
      stage: Stage.RESOLVE,
      reads: [headings],
      writes: [new Export('tree')],
    },
    (params, ctx) => {
      assert.deepEqual(params, { hook: 'tree' })
      return { exports: { tree: Object.keys(ctx.export(headings)).sort() } }
    },
  )
  const { result } = await testing.hookProject(plugin, 'tree', { exports: { headings: { 'b.txt': 1, 'a.txt': 2 } } })
  assert.deepEqual(result.exports, { tree: ['a.txt', 'b.txt'] })
})

test('reading an undeclared or undelivered export fails', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook({ id: 'tree', scope: Scope.PROJECT, stage: Stage.RESOLVE, writes: [] }, (_p, ctx) => {
    ctx.export(new Export('headings'))
  })
  await assert.rejects(testing.hookProject(plugin, 'tree', { exports: { headings: {} } }), /headings/)
  plugin.hook(
    { id: 'late', scope: Scope.PROJECT, stage: Stage.RESOLVE, reads: [new Export('later')], writes: [] },
    (_p, ctx) => {
      ctx.export(new Export('later'))
    },
  )
  await assert.rejects(testing.hookProject(plugin, 'late'), /later.*not been delivered/)
})

test('defines are declared per session', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.defines({ nodes: ['custom:note', { name: 'custom:x', override: true }] })
  const { result } = await testing.call(plugin, 'initialize', { protocol_version: PROTOCOL_VERSION })
  assert.deepEqual(result.capabilities.defines, {
    nodes: [{ name: 'custom:note' }, { name: 'custom:x', override: true }],
  })
})

test('every node kind of the SDK has a member', () => {
  const kinds = require('../native.js').nodeKinds()
  assert.deepEqual(Object.keys(Node), kinds.map((k) => k.toUpperCase()))
})

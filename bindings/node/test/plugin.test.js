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
  Priority,
  Node,
  metadata,
  Collection,
  custom,
  directive,
  role,
  ALL_NODES,
  DOCUMENTS,
  FORMAT,
  PAGES,
  FILES,
} = require('..')
const testing = require('../testing')

const text = (value) => ({ type: 'text', value })
const doc = (...lines) => ({ source: 'a.txt', children: lines.map(text) })

/** A rewrite hook that may change any node, for tests about handlers. */
const REWRITE = { reads: [], writes: [ALL_NODES] }
/** A plugin with one rewrite hook `t`. */
const rewriting = (definition, handler) =>
  definePlugin(definition).hook({ id: 't', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, ...REWRITE }, handler)

function makePlugin() {
  const counts = new Collection('counts', { record: { n: 'integer' } })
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
        if (params.format.name === 'bin') {
          return { output: Buffer.concat([Buffer.from(joined), Buffer.from([0, 255])]), extension: 'dat' }
        }
        return `${ctx.site.title}: ${joined}`
      },
    },
  })
    .hook(
      { id: 'count', scope: Scope.DOCUMENT, stage: Stage.DRAFT, reads: [], writes: [counts] },
      (params) => ({ entries: { counts: [{ n: params.document.children.length }] } }),
    )
    .hook(
      {
        id: 'shout',
        scope: Scope.DOCUMENT,
        stage: Stage.LAYOUT,
        reads: [Node.TEXT, counts],
        writes: [Node.TEXT],
      },
      async (params, ctx) => {
        ctx.info(`shouting with ${JSON.stringify(ctx.entries(counts).map((e) => e.value.n))}`)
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
    render: { formats: [{ name: 'txt' }, { name: 'bin' }] },
    max_concurrency: 1,
  })
  assert.deepEqual(
    hooks.map((h) => [h.id, h.scope, h.stage]),
    [
      ['count', 'document', 'draft'],
      ['shout', 'document', 'layout'],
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
  assert.deepEqual(counted.result, { entries: { counts: [{ n: 2 }] } })

  const { result, events } = await testing.hookDocument(plugin, 'shout', doc('a', 'b'), {
    collections: { counts: [{ source: 'a.txt', value: { n: 2 } }] },
  })
  assert.deepEqual(
    result.document.children.map((n) => n.value),
    ['A', 'B'],
  )
  assert.deepEqual(result.diagnostics, [{ severity: 'hint', message: 'shouted' }])
  assert.deepEqual(events, [{ kind: 'log', level: 'info', message: 'shouting with [2]' }])
})

test('render strings and bytes', async () => {
  const plugin = makePlugin()
  const text = await testing.render(plugin, doc('hi'), 'txt', { site: { title: 'Site' } })
  assert.deepEqual(text.result, { output: Buffer.from('Site: hi'), extension: 'txt' })
  const bin = await testing.render(plugin, doc('hi'), 'bin')
  assert.deepEqual(bin.result, { output: Buffer.from([104, 105, 0, 255]), extension: 'dat' })
})

test('a project hook writes files from pages', async () => {
  const stash = fs.mkdtempSync(path.join(os.tmpdir(), 'lsdocs-node-stash-'))
  const plugin = definePlugin({
    name: 'site',
    render: { formats: ['txt'], handler: () => 'page' },
  }).hook(
    { id: 'files', scope: Scope.PROJECT, stage: Stage.INDEX, reads: [PAGES], writes: [FILES] },
    async (_params, ctx) => {
      const paths = ctx.entries(PAGES).map((e) => e.value.path)
      // File content is bytes, or a file in the stash.
      return {
        entries: {
          files: [
            { path: 'index.txt', content: ctx.stash.write('lists/index.txt', paths.join('\n')) },
            { path: 'raw.bin', content: { bytes: new Uint8Array([0, 255]) } },
          ],
        },
      }
    },
  )
  assert.ok(plugin.capabilities.hooks.some((h) => h.id === 'files'))
  const pages = ['a', 'b'].map((n) => ({
    from: 'lsdocs',
    value: { source: `${n}.txt`, path: `${n}.html`, metadata: {} },
  }))
  const { result } = await testing.hookProject(plugin, 'files', { collections: { pages }, stash })
  assert.deepEqual(result, {
    entries: {
      files: [
        { path: 'index.txt', content: { stash: 'lists/index.txt' } },
        { path: 'raw.bin', content: { bytes: [0, 255] } },
      ],
    },
  })
  assert.equal(fs.readFileSync(path.join(stash, 'lists', 'index.txt'), 'utf8'), 'a.html\nb.html')
  fs.rmSync(stash, { recursive: true, force: true })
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

test('collections round-trip through run', async () => {
  const shape = { record: { n: 'integer' } }
  const plugin = definePlugin({ name: 't', version: '0.1.0' })
    .hook(
      {
        id: 'count',
        scope: Scope.DOCUMENT,
        stage: Stage.EDIT,
        reads: [],
        writes: [{ collection: { name: 'counts', shape } }],
      },
      (params) => ({ entries: { counts: [{ n: params.document.children.length }] } }),
    )
    .hook(
      {
        id: 'sum',
        scope: Scope.PROJECT,
        stage: Stage.EDIT,
        reads: [{ collection: { name: 'counts', shape } }],
        writes: [],
      },
      (_params, ctx) => {
        const n = ctx.entries('counts').reduce((sum, e) => sum + e.value.n, 0)
        return { diagnostics: [{ severity: 'info', message: String(n) }] }
      },
    )
  const a = { source: 'a.md', children: [text('x'), text('y')] }
  const b = { source: 'b.md', children: [text('x'), text('y'), text('z')] }
  const run = await testing.run(plugin, [a, b])
  assert.equal(run.diagnostics.at(-1).message, '5')
  assert.deepEqual(run.entries('counts')[1], { from: 't', source: 'b.md', value: { n: 3 } })
  assert.deepEqual(
    run.documents.map((d) => d.source),
    ['a.md', 'b.md'],
  )
})

test('missing reads or writes is an error naming the hook', () => {
  const plugin = definePlugin({ name: 'p' })
  assert.throws(
    () => plugin.hook({ id: 'toc', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [Node.HEADING] }, () => null),
    /hook `toc` must declare `writes`/,
  )
  assert.throws(
    () => plugin.hook({ id: 'toc', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, writes: [] }, () => null),
    /hook `toc` must declare `reads`/,
  )
})

test('stash paths stay inside, and isUnread is false before initialized', async () => {
  const stash = fs.mkdtempSync(path.join(os.tmpdir(), 'lsdocs-node-stash-'))
  const counts = new Collection('counts', 'integer')
  const plugin = definePlugin({ name: 'p' }).hook(
    { id: 't', scope: Scope.PROJECT, stage: Stage.INDEX, reads: [], writes: [counts] },
    (_params, ctx) => {
      assert.equal(ctx.stash.dir, stash)
      assert.deepEqual([...ctx.stash.read(ctx.stash.write('a.txt', 'x'))], [120])
      assert.equal(ctx.isUnread(counts), false)
      assert.equal(ctx.isUnread('counts'), false)
      ctx.stash.write('../escape.txt', 'x')
    },
  )
  await assert.rejects(testing.hookProject(plugin, 't', { stash }), /not a relative path inside the stash/)
  fs.rmSync(stash, { recursive: true, force: true })
})

test('renderers read and write collections', async () => {
  const words = new Collection('words', 'integer')
  const plugin = definePlugin({
    name: 'r',
    render: {
      formats: ['txt'],
      reads: [PAGES],
      writes: [words],
      handler: (_params, ctx) => {
        const n = ctx.entries(PAGES).length
        return { output: `${n} pages`, entries: { words: [n] } }
      },
    },
  })
  const { render } = plugin.capabilities
  assert.deepEqual(render.reads, [{ ...PAGES }])
  assert.deepEqual(render.writes, [{ ...words }])
  const { result } = await testing.render(plugin, doc(), 'txt', { collections: { pages: [] } })
  assert.deepEqual(result, { output: Buffer.from('0 pages'), extension: 'txt', entries: { words: [0] } })
  assert.throws(
    () => definePlugin({ name: 'r', render: { formats: ['txt'], reads: [Node.TEXT], handler: () => '' } }),
    /collection/,
  )
})

test('parsers declare their built-ins', () => {
  const plugin = definePlugin({
    name: 'rst',
    parse: {
      extensions: ['rst'],
      directives: [{ name: 'note', content: 'blocks' }],
      roles: [{ name: 'ref' }],
      handler: () => ({ children: [] }),
    },
  })
  assert.deepEqual(plugin.capabilities.parse.builtins, {
    directives: [{ name: 'note', content: 'blocks' }],
    roles: [{ name: 'ref' }],
  })
})

test('a hook declaration is sent', () => {
  const plugin = definePlugin({ name: 'p', version: '0.1.0' })
  plugin.hook(
    {
      id: 'toc',
      scope: Scope.DOCUMENT,
      stage: Stage.LAYOUT,
      reads: [Node.SECTION, Node.HEADING],
      writes: [metadata('toc')],
    },
    () => ({ metadata: { toc: [] } }),
  )
  assert.deepEqual(plugin.capabilities.hooks, [
    {
      id: 'toc',
      scope: 'document',
      stage: 'layout',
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
      stage: Stage.INDEX,
      reads: [custom('mermaid'), directive('note'), role('py:*'), PAGES, { node: '*' }],
      writes: [DOCUMENTS],
      priority: Priority.LATE,
    },
    () => null,
  )
  plugin.hook({ id: 'open', scope: Scope.DOCUMENT, stage: Stage.DRAFT, reads: [], writes: [] }, () => null)
  const [all, open] = plugin.capabilities.hooks
  assert.deepEqual(all, {
    id: 'all',
    scope: 'project',
    stage: 'index',
    reads: [{ node: 'custom:mermaid' }, { directive: 'note' }, { role: 'py:*' }, { ...PAGES }, { node: '*' }],
    writes: [{ documents: {} }],
    priority: 700,
  })
  // Empty lists: it reads and writes nothing.
  assert.deepEqual(open, { id: 'open', scope: 'document', stage: 'draft', reads: [], writes: [] })
})

test('priority and the generate stage', () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'g', scope: Scope.PROJECT, stage: Stage.GENERATE, priority: Priority.EARLY, reads: [], writes: [DOCUMENTS] },
    () => null,
  )
  const [g] = plugin.capabilities.hooks
  assert.deepEqual([g.stage, g.priority], ['generate', 300])
  assert.deepEqual(Object.values(Priority), [100, 300, 500, 700, 900])
  assert.deepEqual(Object.keys(Priority), ['FIRST', 'EARLY', 'NORMAL', 'LATE', 'LAST'])
})

test('documents are write-only, and after is gone', () => {
  const plugin = definePlugin({ name: 'p' })
  const spec = { id: 'd', scope: Scope.DOCUMENT, stage: Stage.DRAFT, writes: [] }
  assert.throws(() => plugin.hook({ ...spec, reads: [DOCUMENTS] }, () => null), /documents is write-only/)
  assert.throws(() => plugin.hook({ ...spec, reads: [], after: ['x/y'] }, () => null), /`after` was removed/)
})

test('node kinds come from the SDK', () => {
  assert.deepEqual({ ...Node.SECTION }, { node: 'section' })
  assert.deepEqual({ ...Node.LIST_ITEM }, { node: 'list_item' })
  assert.deepEqual({ ...Node.OBJECT_TARGET }, { node: 'object_target' })
})

test('bad names are type errors', () => {
  assert.throws(() => metadata(''), TypeError)
  assert.throws(() => new Collection('a b'), TypeError)
  assert.throws(() => custom(''), TypeError)
  assert.throws(() => role('py*'), TypeError)
  assert.throws(() => directive(''), TypeError)
  const plugin = definePlugin({ name: 'p' })
  assert.throws(
    () =>
      plugin.hook(
        { id: 'x', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: ['heading'], writes: [] },
        () => null,
      ),
    TypeError,
  )
  assert.throws(
    () => plugin.hook({ id: 'x', scope: 'galaxy', stage: Stage.LAYOUT, ...REWRITE }, () => null),
    TypeError,
  )
  assert.throws(() => plugin.hook({ id: 'x', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, ...REWRITE }, 5), TypeError)
})

test('an inspect hook returns metadata and entries', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    {
      id: 'toc',
      scope: Scope.DOCUMENT,
      stage: Stage.LAYOUT,
      reads: [],
      writes: [metadata('toc'), metadata('old'), new Collection('headings', 'integer')],
    },
    (params) => {
      assert.equal(params.hook, 'toc')
      const n = params.document.children.length
      return { metadata: { toc: [n], old: null }, entries: { headings: [n] }, dependencies: ['x.txt'] }
    },
  )
  // No node kind written, so it is an inspect hook.
  const { result } = await testing.hookDocument(plugin, 'toc', doc('a', 'b'))
  assert.deepEqual(result.metadata, { toc: [2], old: null })
  assert.deepEqual(result.entries, { headings: [2] })
  assert.deepEqual(result.dependencies, ['x.txt'])
  assert.equal(result.document, undefined)
})

test('an inspect hook cannot return a document', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'toc', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [metadata('toc')] },
    (params) => params.document,
  )
  await assert.rejects(testing.hookDocument(plugin, 'toc', doc('a')), /toc.*cannot return a document/)
})

test('undeclared writes are errors', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'toc', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [metadata('toc')] },
    () => ({ metadata: { other: 1 } }),
  )
  await assert.rejects(testing.hookDocument(plugin, 'toc', doc('a')), /other/)
  plugin.hook({ id: 'more', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [] }, () => ({
    entries: { undeclared: [1] },
  }))
  await assert.rejects(testing.hookDocument(plugin, 'more', doc('a')), /undeclared/)
})

test('a rewrite hook returns the document', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook(
    { id: 'shout', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [Node.TEXT], writes: [Node.TEXT] },
    (params) => {
      for (const node of params.document.children) node.value = node.value.toUpperCase()
      return params.document
    },
  )
  // Writing every node kind makes it a rewrite hook too.
  plugin.hook({ id: 'any', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, ...REWRITE }, async (params) => ({
    document: params.document,
  }))
  const { result } = await testing.hookDocument(plugin, 'shout', doc('a'))
  assert.deepEqual(result.document.children, [text('A')])
  const again = await testing.hookDocument(plugin, 'any', doc('a'))
  assert.deepEqual(again.result.document.children, [text('a')])
})

test('a project hook reads entries through the context', async () => {
  const plugin = definePlugin({ name: 'p' })
  const headings = new Collection('headings', 'integer')
  plugin.hook(
    {
      id: 'tree',
      scope: Scope.PROJECT,
      stage: Stage.EDIT,
      reads: [headings],
      writes: [new Collection('tree', { list: 'string' })],
    },
    (params, ctx) => {
      assert.deepEqual(params, { hook: 'tree' })
      return { entries: { tree: [ctx.entries(headings).map((e) => e.source).sort()] } }
    },
  )
  const headingEntries = [
    { source: 'b.txt', value: 1 },
    { source: 'a.txt', value: 2 },
  ]
  const { result } = await testing.hookProject(plugin, 'tree', { collections: { headings: headingEntries } })
  assert.deepEqual(result.entries, { tree: [['a.txt', 'b.txt']] })
})

test('reading an undeclared or undelivered collection fails', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.hook({ id: 'tree', scope: Scope.PROJECT, stage: Stage.EDIT, reads: [], writes: [] }, (_p, ctx) => {
    ctx.entries('headings')
  })
  await assert.rejects(testing.hookProject(plugin, 'tree', { collections: { headings: [] } }), /headings/)
  plugin.hook(
    { id: 'late', scope: Scope.PROJECT, stage: Stage.EDIT, reads: [new Collection('later')], writes: [] },
    (_p, ctx) => {
      ctx.entries('later')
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

test('declared descriptions reach the host', async () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.defines({
    directives: [
      {
        name: 'aside',
        description: 'A side note.',
        options: { class: 'value', hidden: { kind: 'flag', description: 'Leave it out.' } },
      },
    ],
    roles: [{ name: 'kbd', description: 'A key.' }],
  })
  const { result } = await testing.call(plugin, 'initialize', { protocol_version: PROTOCOL_VERSION })
  assert.deepEqual(result.capabilities.defines.directives, [
    {
      name: 'aside',
      description: 'A side note.',
      options: { class: 'value', hidden: { kind: 'flag', description: 'Leave it out.' } },
    },
  ])
  assert.deepEqual(result.capabilities.defines.roles, [{ name: 'kbd', description: 'A key.' }])
})

test('every node kind of the SDK has a member', () => {
  const kinds = require('../native.js').nodeKinds()
  assert.deepEqual(Object.keys(Node), kinds.map((k) => k.toUpperCase()))
})

const PDF = { name: 'pdf', markup: 'typst' }

test('collections are kept by format', async () => {
  const nav = new Collection('nav', 'string')
  const plugin = definePlugin({ name: 'x' }).hook(
    { id: 'read', scope: Scope.PROJECT, stage: Stage.INDEX, reads: [nav, FORMAT], writes: [], formats: ['pdf'] },
    (_params, ctx) => ({
      diagnostics: [{ severity: 'info', message: `${ctx.format.name} ${ctx.entries(nav).map((e) => e.value)}` }],
    }),
  )
  assert.deepEqual(plugin.capabilities.hooks[0].formats, ['pdf'])
  for (const [format, name] of [[PDF, 'pdf'], ['html', 'html']]) {
    const { result } = await testing.call(plugin, 'hook/project', { hook: 'read', format }, {
      collections: { nav: [{ value: name }] },
    })
    assert.equal(result.diagnostics[0].message, `${name} ${name}`)
  }
})

test('the format needs a declaration', async () => {
  const plugin = definePlugin({ name: 'x' }).hook(
    { id: 'ask', scope: Scope.PROJECT, stage: Stage.INDEX, reads: [], writes: [] },
    (_params, ctx) => ({ diagnostics: [{ severity: 'info', message: ctx.format.name }] }),
  )
  await assert.rejects(testing.hookProject(plugin, 'ask'), /FORMAT/)
})

test('plugins draw their nodes', async () => {
  const plugin = definePlugin({ name: 'x' })
    .defines({ nodes: ['custom:button'] })
    .draw({ kind: 'button', markups: ['html', 'typst'] }, ({ node, format }, ctx) => {
      assert.deepEqual(ctx.format, format)
      if (format.markup === 'typst') return
      return {
        nodes: ['<b>', ...node.children, '</b>'],
        files: [{ path: 'b.svg', content: { bytes: Buffer.from('x') } }],
      }
    })
  const link = { type: 'link', url: 'a.md', children: [{ type: 'text', value: 'Go' }] }
  const node = { type: 'custom', kind: 'button', children: [link] }
  const { result } = await testing.draw(plugin, [node])
  const raw = (value) => ({ type: 'raw', format: 'html', value })
  assert.deepEqual(result.drawn, [[raw('<b>'), link, raw('</b>')]])
  assert.equal(result.files[0].path, 'b.svg')
  assert.deepEqual((await testing.draw(plugin, [node], PDF)).result.drawn, [null])
})

test('renderers give their formats', async () => {
  const handler = ({ format }, ctx) => {
    assert.deepEqual(ctx.format, format)
    return `${format.markup} ${ctx.drawnFiles.length}`
  }
  const formats = ['txt', { ...PDF, separate: true, pages: false }]
  const plugin = definePlugin({ name: 'x', render: { formats, draws: ['custom:x'], handler } })
  assert.equal(plugin.capabilities.render.formats[1].pages, false)
  const { result } = await testing.render(plugin, doc(), PDF)
  assert.equal(result.output.toString(), 'typst 0')
  assert.throws(() => definePlugin({ name: 'x', render: { formats: [{ markup: 'x' }], handler } }), /format/)
})

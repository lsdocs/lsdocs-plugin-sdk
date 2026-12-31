'use strict'

// The JS port of transform-toc lists marked nodes as the Rust one does: its
// hook runs on the cases in tests/toc/items.json (at the repository root),
// whose `toc` metadata (null for none), and document with `inline = true`
// (`inlined`), are what the Rust plugin makes of them.

const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const testing = require('../testing')
const plugin = require('../examples/transform-toc')

const ITEMS = path.resolve(__dirname, '../../../tests/toc/items.json')

async function run({ depth, children }, inline) {
  const { result } = await testing.hookDocument(
    plugin,
    'toc',
    { source: 'a.md', children },
    {
      settings: { 'lsdocs/toc/settings.toml': `depth = ${depth} # levels\ninline = ${inline} # a list\n` },
      config: { dir: '.', name: 'toc' },
    },
  )
  return result.document
}

for (const item of JSON.parse(fs.readFileSync(ITEMS, 'utf8'))) {
  test(`toc items: ${item.name}`, async () => {
    for (const inline of [false, true]) {
      const document = await run(item, inline)
      assert.deepEqual(document.metadata?.toc ?? null, item.toc)
      if (inline && item.inlined) assert.deepEqual(document.children, item.inlined)
    }
  })
}

test('toc items: pages with only anchors are read', () => {
  const [hook] = plugin.capabilities.hooks
  assert.deepEqual(
    hook.reads.map((read) => read.node),
    ['section', 'heading', 'object_target', 'anchor'],
  )
})

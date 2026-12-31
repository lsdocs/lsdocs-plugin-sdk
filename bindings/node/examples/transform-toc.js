'use strict'

/**
 * A JavaScript port of the first-party `transform-toc` plugin, type-checked
 * against the package's `.d.ts` (`npm run typecheck`).
 *
 * Collects each document's section tree and writes it to the document's
 * `toc` metadata: `[{id, title, level, children}]`. A first section with a
 * level 1 heading is the page title and is left out. A custom node with a
 * `toc` attribute (`{title, name, kind}`, the last two optional) and an
 * anchor as its first child is listed too, wherever it is, as
 * `{id, title, name, kind, children}`: no `level`, and `name` and `kind`
 * only if given. With the setting `inline = true` it also inserts a nested
 * list of links to the sections (never to marked nodes) into the
 * document's first section, right after its title. Documents with nothing
 * to list are left alone. Setting `depth` (default 3) is the deepest
 * heading level listed; the marked nodes in a section too deep are listed
 * in its place.
 *
 * Its output must match the Rust plugin exactly; see test/toc-port.test.js
 * and test/toc-items.test.js.
 */

/** @typedef {import('..').Node} Node */
/**
 * A section's entry has a `level`; a marked node's may have a `name` and `kind`.
 * @typedef {{ id: string, title: string, level?: number, name?: string, kind?: string, children: Entry[] }} Entry
 */

/** @type {typeof import('..')} */
const { custom, definePlugin, Scope, Stage, Node: Kind, metadata } = require('..')

/**
 * @param {Node[]} nodes
 * @returns {string}
 */
function plainText(nodes) {
  return nodes
    .map((node) => {
      if (node.type === 'text' || node.type === 'inline_code') return node.value
      if (node.type === 'image') return node.alt ?? ''
      if (node.type === 'code_block') return ''
      return 'children' in node ? plainText(node.children) : ''
    })
    .join('')
}

/**
 * The sections among `nodes`, and in custom nodes among them, as entries,
 * leaving out sections whose title is deeper than `depth`. With `marked`,
 * also the custom nodes that ask for it; those in a section that is left
 * out, or in any other node, take its place.
 * @param {Node[]} nodes
 * @param {number} depth
 * @param {boolean} marked
 * @returns {Entry[]}
 */
function entries(nodes, depth, marked) {
  /** @type {Entry[]} */
  const out = []
  for (const node of nodes) {
    const children = ('children' in node && node.children) || []
    if (node.type === 'section') {
      const entry = sectionEntry(node, depth, marked)
      if (entry) out.push(entry)
      else if (marked) out.push(...onlyMarked(children))
    } else if (node.type === 'custom') {
      const inner = entries(children, depth, marked)
      const entry = marked ? markedEntry(node) : undefined
      if (entry) out.push({ ...entry, children: inner })
      else out.push(...inner)
    } else if (marked) {
      out.push(...onlyMarked(children))
    }
  }
  return out
}

/**
 * The entries of the marked nodes among `nodes`, in what is not listed
 * itself: no section there is, as none is shallow enough.
 * @param {Node[]} nodes
 */
function onlyMarked(nodes) {
  return entries(nodes, 0, true)
}

/**
 * A section's entry, unless its title is deeper than `depth` or it has no
 * id or title.
 * @param {Extract<Node, { type: 'section' }>} section
 * @param {number} depth
 * @param {boolean} marked
 * @returns {Entry | undefined}
 */
function sectionEntry(section, depth, marked) {
  const [heading, ...rest] = section.children ?? []
  if (section.id == null || heading?.type !== 'heading' || heading.level > depth) return undefined
  return {
    id: section.id,
    title: plainText(heading.children),
    level: heading.level,
    children: entries(rest, depth, marked),
  }
}

/**
 * The entry, its children still empty, of a custom node whose `toc`
 * attribute asks for one: it needs a title, and an anchor as its first
 * child. The attribute is another plugin's, so it may be anything.
 * @param {Extract<Node, { type: 'custom' }>} node
 * @returns {Entry | undefined}
 */
function markedEntry(node) {
  const toc = /** @type {{ title?: unknown, name?: unknown, kind?: unknown } | null | undefined} */ (node.attrs?.toc)
  const anchor = node.children?.[0]
  if (typeof toc?.title !== 'string') return undefined
  if (anchor?.type !== 'object_target' && anchor?.type !== 'anchor') return undefined
  /** @type {Entry} */
  const entry = { id: anchor.id, title: toc.title, children: [] }
  if (typeof toc.name === 'string') entry.name = toc.name
  if (typeof toc.kind === 'string') entry.kind = toc.kind
  return entry
}

/**
 * A list of links to `items`, with each item's children nested inside it.
 * @param {Entry[]} items
 * @returns {Node}
 */
function linkList(items) {
  return {
    type: 'list',
    children: items.map((item) => {
      /** @type {Node[]} */
      const children = [
        {
          type: 'paragraph',
          children: [{ type: 'link', url: `#${item.id}`, children: [{ type: 'text', value: item.title }] }],
        },
      ]
      if (item.children.length > 0) children.push(linkList(item.children))
      return /** @type {Node} */ ({ type: 'list_item', children })
    }),
  }
}

// Its settings are lsdocs' own plugin's: `.config/lsdocs/<name>/settings.toml`.
const SETTINGS = 'lsdocs/{name}/settings.toml'

/**
 * The `depth` in a settings file's text (one `depth = N` line).
 * @param {string | null | undefined} text
 */
function depthIn(text) {
  const match = /^\s*depth\s*=\s*(\d+)\s*(#.*)?$/m.exec(text ?? '')
  return match ? Number(match[1]) : 3
}

/**
 * Whether a settings file's text has `inline = true`.
 * @param {string | null | undefined} text
 */
function inlineIn(text) {
  return /^\s*inline\s*=\s*true\s*(#.*)?$/m.test(text ?? '')
}

const plugin = definePlugin({
  name: 'transform-toc-js',
  version: '0.1.0',
  configFiles: [SETTINGS],
})

// Reads the section tree and the anchors of marked nodes (a page of those may
// have no heading); writes the `toc` metadata, and with `inline = true` the
// `custom:toc` node inserted into the first section and the list nodes inside
// it (declared either way: it only adds ordering).
plugin.hook(
  {
    id: 'toc',
    scope: Scope.DOCUMENT,
    stage: Stage.LAYOUT,
    reads: [Kind.SECTION, Kind.HEADING, Kind.OBJECT_TARGET, Kind.ANCHOR],
    writes: [metadata('toc'), custom('toc'), Kind.LIST, Kind.LIST_ITEM, Kind.PARAGRAPH, Kind.LINK, Kind.TEXT],
  },
  (params, ctx) => {
    const { document } = params
    const text = ctx.settings?.[SETTINGS.replace('{name}', ctx.config.name)]
    const depth = depthIn(text)
    const listed = entries(document.children, depth, true)
    // The page title (a level 1 first section) is not an entry.
    const first = listed.findIndex((entry) => entry.level !== undefined)
    if (listed[first]?.level === 1) listed.splice(first, 1, ...listed[first].children)
    if (listed.length > 0) document.metadata = { ...document.metadata, toc: listed }
    // The inline list holds sections only, without the first one, whatever
    // its level is.
    const sections = entries(document.children, depth, false)
    const items = [...(sections[0]?.children ?? []), ...sections.slice(1)]
    const title = document.children.find((n) => n.type === 'section')
    if (inlineIn(text) && items.length > 0 && title) {
      title.children ??= []
      const at = title.children[0]?.type === 'heading' ? 1 : 0
      title.children.splice(at, 0, { type: 'custom', kind: 'toc', children: [linkList(items)] })
    }
    return document
  },
)

module.exports = plugin

if (require.main === module) {
  plugin.main()
}

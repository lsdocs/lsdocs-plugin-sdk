// Type-level checks, run by `npm run typecheck` (tsc --noEmit): a hook's
// handler return type follows what it writes.
import { ALL_NODES, Collection, Node, PAGES, Scope, Stage, custom, definePlugin, directive, metadata } from '..'
import type { Document } from '..'

const plugin = definePlugin({ name: 'types' })
declare const doc: Document

// An inspect hook (writes no node kind) returns metadata and entries.
plugin.hook(
  {
    id: 'a',
    scope: Scope.DOCUMENT,
    stage: Stage.LAYOUT,
    reads: [],
    writes: [metadata('toc'), new Collection<number>('n', 'integer')],
  },
  (params) => ({ metadata: { toc: params.document.children.length }, entries: { n: [1] } }),
)

// ...and cannot return a document.
plugin.hook(
  { id: 'b', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [metadata('toc')] },
  // @ts-expect-error an inspect hook cannot return a document
  () => ({ document: doc }),
)
plugin.hook(
  { id: 'b2', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [metadata('toc')] },
  // @ts-expect-error nor a bare document
  (params) => params.document,
)

// A hook that writes a node kind, a custom kind, a directive or every node returns a document.
plugin.hook(
  { id: 'c', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [Node.TEXT], writes: [Node.TEXT] },
  (params) => params.document,
)
plugin.hook({ id: 'd', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [custom('x')] }, async (p) => ({
  document: p.document,
}))
plugin.hook(
  { id: 'e', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [ALL_NODES] },
  (p) => p.document,
)
plugin.hook(
  { id: 'e2', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [directive('note')] },
  (p) => p.document,
)

// Reads and writes are required.
// @ts-expect-error writes is missing
plugin.hook({ id: 'f', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [] }, (p) => p.document)

// A rewrite hook must return a document, not metadata.
plugin.hook(
  { id: 'g', scope: Scope.DOCUMENT, stage: Stage.LAYOUT, reads: [], writes: [Node.TEXT] },
  // @ts-expect-error a rewrite hook returns a document
  () => 5,
)

// Entries are typed by their handle.
const count = new Collection<number>('count', 'integer')
plugin.hook({ id: 'h', scope: Scope.PROJECT, stage: Stage.INDEX, reads: [count, PAGES], writes: [] }, (_p, ctx) => {
  const n: number = ctx.entries(count)[0].value
  // @ts-expect-error the handle says number
  const s: string = ctx.entries(count)[0].value
  const path: string = ctx.entries(PAGES)[0].value.path
  return { diagnostics: [{ severity: 'info', message: `${n} ${s} ${path}` }] }
})

// Declarations take descriptions; an option is a kind or `{ kind, description }`.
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
// @ts-expect-error: not an option kind
plugin.defines({ directives: [{ name: 'x', options: { class: 'maybe' } }] })

// A command returns its exit code (or nothing, for 0).
plugin.command('count', 'Count the arguments', (args: string[], cwd: string) => args.length + cwd.length)
plugin.command('noop', 'Do nothing', async () => {}, { each: true })
// @ts-expect-error: an exit code is a number
plugin.command('bad', 'Return a string', () => 'no')

// Code with a link in it, to a type that nothing may document.
const code: Document = {
  source: 'a.md',
  children: [
    {
      type: 'code_block',
      value: 'Id make();',
      children: [
        {
          type: 'pending_reference',
          domain: 'cpp',
          role: 'any',
          target: 'geo::Id',
          explicit: true,
          optional: true,
          children: [{ type: 'text', value: 'Id' }],
        },
        { type: 'text', value: ' make();' },
      ],
    },
    { type: 'code_block', value: 'plain' },
    { type: 'object_target', id: 'Id', domain: 'cpp', kind: 'struct', name: 'geo::Id' },
  ],
}
void code

// An admonition that folds says how it starts.
const folded: Document['children'][number] = { type: 'admonition', kind: 'note', collapsible: 'closed', children: [] }
// @ts-expect-error neither is it a flag
const flagged: Document['children'][number] = { type: 'admonition', kind: 'note', collapsible: true, children: [] }
void [folded, flagged]

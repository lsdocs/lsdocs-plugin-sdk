// Type-level checks, run by `npm run typecheck` (tsc --noEmit): a hook's
// handler return type follows what it writes.
import { ANY, Export, Node, Scope, Stage, custom, definePlugin, metadata } from '..'
import type { Document } from '..'

const plugin = definePlugin({ name: 'types' })
declare const doc: Document

// An inspect hook (writes no node kind) returns metadata and exports.
plugin.hook(
  { id: 'a', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [metadata('toc'), new Export<number>('n')] },
  (params) => ({ metadata: { toc: params.document.children.length }, exports: { n: 1 } }),
)

// ...and cannot return a document.
plugin.hook(
  { id: 'b', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [metadata('toc')] },
  // @ts-expect-error an inspect hook cannot return a document
  () => ({ document: doc }),
)
plugin.hook(
  { id: 'b2', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [metadata('toc')] },
  // @ts-expect-error nor a bare document
  (params) => params.document,
)

// A hook that writes a node kind, a custom kind or anything returns a document.
plugin.hook({ id: 'c', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [Node.TEXT] }, (params) => params.document)
plugin.hook({ id: 'd', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [custom('x')] }, async (p) => ({
  document: p.document,
}))
plugin.hook({ id: 'e', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [ANY] }, (p) => p.document)
// Without `writes`, it writes anything.
plugin.hook({ id: 'f', scope: Scope.DOCUMENT, stage: Stage.DECORATE }, (p) => p.document)

// A rewrite hook must return a document, not metadata.
plugin.hook(
  { id: 'g', scope: Scope.DOCUMENT, stage: Stage.DECORATE, writes: [Node.TEXT] },
  // @ts-expect-error a rewrite hook returns a document
  () => 5,
)

// Exports are typed by their handle.
const count = new Export<number>('count')
plugin.hook({ id: 'h', scope: Scope.PROJECT, stage: Stage.ASSEMBLE, reads: [count] }, (_p, ctx) => {
  const n: number = ctx.export(count)
  // @ts-expect-error the handle says number
  const s: string = ctx.export(count)
  return { exports: { n, s } }
})

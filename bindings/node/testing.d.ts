import type { Document, Plugin, ProjectInfo, RenderedPage, SiteInfo } from './index'

export interface CallOptions {
  project?: ProjectInfo
  site?: SiteInfo
  /** `ctx.settings`, as given; without them, the plugin's `configFiles` are read from `config.dir`. */
  settings?: unknown
  /** `ctx.config`. */
  config?: { dir: string; name: string }
  /** For hooks: the values the host delivers before the hook runs, by export name. */
  exports?: Record<string, unknown>
}

export interface Event {
  kind: 'log' | 'progress' | 'diagnostics'
  [key: string]: unknown
}

export interface Reply<R = any> {
  result: R
  events: Event[]
}

export declare function call(
  plugin: Plugin,
  method: 'initialize' | 'parse' | 'parse/transform/each' | 'render/transform/each' | 'render' | 'render/transform/all' | 'hook/document' | 'hook/project',
  params?: unknown,
  options?: CallOptions,
): Promise<Reply>
export declare function parse(plugin: Plugin, source: string, text: string, options?: CallOptions): Promise<Reply>
export declare function read(plugin: Plugin, document: Document, options?: CallOptions): Promise<Reply>
export declare function apply(
  plugin: Plugin,
  document: Document,
  collected?: Record<string, unknown> | null,
  options?: CallOptions,
): Promise<Reply>
export declare function render(
  plugin: Plugin,
  document: Document,
  format?: string,
  options?: CallOptions,
): Promise<Reply<{ output: Buffer; extension: string }>>
export declare function renderAll(
  plugin: Plugin,
  pages: RenderedPage[],
  format?: string,
  options?: CallOptions,
): Promise<Reply<{ files?: Array<{ path: string; output: Buffer }> }>>
/** Runs the document hook `hook` on `document`; the result is the protocol's (`document`, `metadata`, `exports`, ...). */
export declare function hookDocument(plugin: Plugin, hook: string, document: Document, options?: CallOptions): Promise<Reply>
/** Runs the project hook `hook`; give the exports it reads as `options.exports`. */
export declare function hookProject(plugin: Plugin, hook: string, options?: CallOptions): Promise<Reply>

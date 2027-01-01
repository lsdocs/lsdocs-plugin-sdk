import type { Diagnostic, Document, Entry, FormatInfo, Node, Plugin, ProjectInfo, SiteInfo } from './index'

export interface CallOptions {
  project?: ProjectInfo
  site?: SiteInfo
  /** `ctx.settings`, as given; without them, the plugin's `configFiles` are read from `config.dir`. */
  settings?: unknown
  /** `ctx.config`. */
  config?: { dir: string; name: string }
  /**
   * The entries the host delivers before the call, by collection name
   * (`from` defaults to `"test"`).
   */
  collections?: Record<string, Array<Partial<Entry> & { value: unknown }>>
  /** The session's stash directory (`ctx.stash.dir`). */
  stash?: string
}

/** What `run` produced. */
export interface Run {
  /** The documents after every hook, generated ones included. */
  documents: Document[]
  /** The diagnostics the hooks reported: document hooks' by document, then project hooks'. */
  diagnostics: Diagnostic[]
  /** The entries written to each collection. */
  collections: Record<string, Entry[]>
  events: Event[]
  /** The entries written to the collection `name`. */
  entries(name: string): Entry[]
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
  method: 'initialize' | 'parse' | 'render' | 'draw' | 'hook/document' | 'hook/project',
  params?: unknown,
  options?: CallOptions,
): Promise<Reply>
export declare function parse(plugin: Plugin, source: string, text: string, options?: CallOptions): Promise<Reply>
export declare function render(
  plugin: Plugin,
  document: Document,
  format?: string | FormatInfo,
  options?: CallOptions,
): Promise<Reply<{ output: Buffer; extension: string }>>
/** Has the plugin draw `nodes`; `drawn` has what stands for each, or null. */
export declare function draw(
  plugin: Plugin,
  nodes: Node[],
  format?: string | FormatInfo,
  options?: CallOptions & { source?: string },
): Promise<Reply<{ drawn: Array<Node[] | null>; files?: unknown[]; dependencies?: string[] }>>
/** Runs the document hook `hook` on `document`; the result is the protocol's (`document`, `metadata`, `entries`, ...). */
export declare function hookDocument(plugin: Plugin, hook: string, document: Document, options?: CallOptions): Promise<Reply>
/** Runs the project hook `hook`; give the collections it reads as `options.collections`. */
export declare function hookProject(plugin: Plugin, hook: string, options?: CallOptions): Promise<Reply>
/**
 * Runs every hook over `documents` as the host would, delivering
 * collections between them (`index` and `audit` hooks do not run).
 */
export declare function run(
  plugin: Plugin,
  documents: Document[],
  options?: Omit<CallOptions, 'collections'>,
): Promise<Run>

/** What `runCommand` resolves to. */
export interface CommandRun {
  /** The exit code the `command` request returned. */
  exitCode: number
  /** The program's exit status (null if a signal ended it). */
  status: number | null
  stdout: Buffer
  stderr: Buffer
}

/** Runs the command `name` in the plugin program `argv` as the host does, over a pipe. */
export declare function runCommand(argv: string[], name: string, args?: string[], cwd?: string): Promise<CommandRun>

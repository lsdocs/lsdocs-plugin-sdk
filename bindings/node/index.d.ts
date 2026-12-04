/**
 * Write lsdocs plugins in JavaScript or TypeScript. See index.js for an
 * example. Types follow the protocol schemas in `schema/`.
 */

/** A byte range in the source text (end exclusive). */
export interface Span {
  start: number
  end: number
}

interface NodeBase {
  span?: Span
}

interface Parent extends NodeBase {
  children: Node[]
}

/** A node in the document tree, tagged by `type`. */
export type Node =
  | ({ type: 'section'; id?: string } & Parent)
  | ({ type: 'heading'; level: number; id?: string } & Parent)
  | ({ type: 'paragraph' } & Parent)
  | ({ type: 'list'; ordered?: boolean; start?: number } & Parent)
  | ({ type: 'list_item'; checked?: boolean } & Parent)
  | ({ type: 'block_quote' } & Parent)
  | ({ type: 'code_block'; language?: string; info?: string; value: string } & NodeBase)
  | ({ type: 'table'; align?: Array<'none' | 'left' | 'center' | 'right'> } & Parent)
  | ({ type: 'table_row'; header?: boolean } & Parent)
  | ({ type: 'table_cell' } & Parent)
  | ({ type: 'thematic_break' } & NodeBase)
  | ({ type: 'raw'; format: string; value: string } & NodeBase)
  | ({ type: 'text'; value: string } & NodeBase)
  | ({ type: 'emphasis' } & Parent)
  | ({ type: 'strong' } & Parent)
  | ({ type: 'inline_code'; value: string } & NodeBase)
  | ({ type: 'link'; url: string; title?: string; target?: LinkTarget } & Parent)
  | ({ type: 'image'; url: string; alt?: string; title?: string } & NodeBase)
  | ({ type: 'line_break' } & NodeBase)
  | ({ type: 'admonition'; kind: string; title?: string } & Parent)
  | ({ type: 'definition_list' } & Parent)
  | ({ type: 'definition_term' } & Parent)
  | ({ type: 'definition_description' } & Parent)
  | ({ type: 'footnote_reference'; label: string } & NodeBase)
  | ({ type: 'footnote_definition'; label: string } & Parent)
  | ({ type: 'math'; value: string; display?: boolean } & NodeBase)
  | ({ type: 'figure'; id?: string } & Parent)
  | ({ type: 'caption' } & Parent)
  | ({ type: 'anchor'; id: string } & NodeBase)
  | ({ type: 'custom'; kind: string; attrs?: Record<string, unknown> } & Parent)

/**
 * Where a cross-reference link points inside the site: a document (source
 * path) and/or an anchor, or an unresolved `label`.
 */
export interface LinkTarget {
  document?: string
  anchor?: string
  label?: string
}

/** A parsed source document. */
export interface Document {
  source: string
  metadata?: Record<string, unknown>
  children: Node[]
}

export interface Diagnostic {
  severity: 'error' | 'warning' | 'info' | 'hint'
  message: string
  source?: string
  span?: Span
  code?: string
}

/** The project being built. */
export interface ProjectInfo {
  /** Absolute path of the project directory; resolve option paths against it. */
  root?: string
  /** Absolute path of the source directory, which document sources are relative to. */
  source_dir?: string
  /** Every source file (documents and assets), relative to the source directory, sorted. */
  files?: string[]
}

/** The site the project renders to. */
export interface SiteInfo {
  title?: string
  base_url?: string
}

/** What a handler receives alongside its params. */
export interface Context {
  readonly project: ProjectInfo
  readonly site: SiteInfo
  /**
   * The plugin's settings: each of its `configFiles` (`{name}` resolved)
   * mapped to its text, or null if missing.
   */
  readonly settings: Record<string, string | null> | null
  /** `dir` (the project's `.config/`) and `name` (the plugin's name in the project config). */
  readonly config: { dir: string; name: string }
  log(level: 'error' | 'warn' | 'info' | 'debug' | 'trace', message: string): void
  debug(message: string): void
  info(message: string): void
  warn(message: string): void
  progress(message: string, percentage?: number): void
  diagnostic(diagnostic: Diagnostic): void
  /**
   * The value of an export the running hook declares in its `reads`, as
   * delivered (for a per-document export, an object from document source to
   * value). Throws if the hook does not declare it or it was not delivered.
   */
  export<T>(handle: Export<T>): T
}

export interface ParseParams {
  source: string
  text: string
  /** Present when `text` is a piece of a document: return its nodes as `document.children`. */
  fragment?: { context?: 'block' | 'inline' }
  /** Where `text` really comes from, for diagnostics: its file and byte offset in it. */
  origin?: { source: string; offset?: number }
}
export interface ParseResult {
  document: Document
  diagnostics?: Diagnostic[]
}
export interface ReadParams {
  document: Document
}
export interface ReadResult {
  data: unknown
  diagnostics?: Diagnostic[]
}
export interface ApplyParams {
  document: Document
  /** Collected data from every document, keyed by source; null without `parse/transform/each`. */
  collected: Record<string, unknown> | null
}
export interface ApplyResult {
  document: Document
  diagnostics?: Diagnostic[]
}
export interface RenderParams {
  document: Document
  format: string
}
export interface RenderResult {
  output: string | Uint8Array
  extension?: string
  diagnostics?: Diagnostic[]
  /** Data about the page, handed back in `renderAll`'s `pages` (cached with the page). */
  data?: unknown
}
/** A page written by the render phase. */
export interface RenderedPage {
  source: string
  /** Output path, relative to the output directory. */
  path: string
  metadata?: Record<string, unknown>
  /** The `data` its render returned, if any. */
  data?: unknown
}
export interface RenderAllParams {
  format: string
  pages: RenderedPage[]
}
/** A file no single page makes, to write, e.g. a sitemap. */
export interface OutputFile {
  path: string
  output: string | Uint8Array
}
export interface RenderAllResult {
  files?: OutputFile[]
  diagnostics?: Diagnostic[]
}

type MaybePromise<T> = T | Promise<T>
type Handler<P, R> = (params: P, ctx: Context) => MaybePromise<R>

/** A plugin's definition. Each phase is optional. */
export interface PluginDefinition {
  name: string
  version?: string
  /** Requests handled at once (default 1). */
  maxConcurrency?: number
  /**
   * The files the plugin reads its settings from, relative to `.config/`,
   * `{name}` standing for its name in the site config (lsdocs' own plugins
   * use `lsdocs/{name}/settings.toml`). Read when the session starts.
   */
  configFiles?: string[]
  parse?: { extensions: string[]; handler: Handler<ParseParams, ParseResult | Document> }
  /** @deprecated Declare a hook with `Plugin.hook` instead. */
  read?:
    | Handler<ReadParams, ReadResult | unknown>
    | { handler: Handler<ReadParams, ReadResult | unknown> }
  /** @deprecated Declare a hook with `Plugin.hook` instead. */
  transform?:
    | Handler<ApplyParams, ApplyResult | Document>
    | { nodes?: string[]; handler: Handler<ApplyParams, ApplyResult | Document> }
  render?: {
    formats: string[]
    handler: Handler<RenderParams, RenderResult | string | Uint8Array>
  }
  /**
   * Called once after every page is rendered; returns files no single page makes (or
   * just the list of them). Needs `render`.
   *
   * @deprecated Declare a project hook in the `assemble` stage with `Plugin.hook` instead.
   */
  renderAll?:
    | Handler<RenderAllParams, RenderAllResult | OutputFile[]>
    | { handler: Handler<RenderAllParams, RenderAllResult | OutputFile[]> }
}

/** A piece of data a hook reads or writes, as declared to the host. */
export type DataItem =
  | { node: string }
  | { metadata: string }
  | { export: string }
  | { any: object }
  | { documents: object }

/** A hook as the plugin declares it to the host. */
export interface HookDeclaration {
  id: string
  scope: Scope
  stage: Stage
  reads?: DataItem[]
  writes?: DataItem[]
  before?: string[]
  after?: string[]
}

export interface Capabilities {
  parse?: { extensions: string[] }
  /** @deprecated Legacy transformers are reported as `hooks`. */
  transform?: { nodes?: string[]; each: boolean }
  /** `all` is deprecated: a legacy `renderAll` is reported as a hook. */
  render?: { formats: string[]; all?: boolean }
  hooks?: HookDeclaration[]
  defines?: Defines
  max_concurrency?: number
  cache?: string
}

/** What a hook runs on. */
export type Scope = 'document' | 'project'
export declare const Scope: { readonly DOCUMENT: 'document'; readonly PROJECT: 'project' }

/** The phase of the build a hook runs in; stages run in this order. */
export type Stage = 'structure' | 'resolve' | 'decorate' | 'assemble'
export declare const Stage: {
  /** Shapes the document tree. */
  readonly STRUCTURE: 'structure'
  /** Resolves references and collects project data. */
  readonly RESOLVE: 'resolve'
  /** Adds to the resolved documents. */
  readonly DECORATE: 'decorate'
  /** Puts together what rendering needs. */
  readonly ASSEMBLE: 'assemble'
}

/** A node kind in a hook's `reads` or `writes`. */
export interface NodeKind<K extends string = string> {
  readonly node: K
}
/** A metadata key in a hook's `reads` or `writes`. */
export interface MetadataKey {
  readonly metadata: string
}
/** Anything, in a hook's `reads` or `writes`. */
export interface AnyData {
  readonly any: object
}
/** The set of documents itself, in a hook's `reads` or `writes`. */
export interface DocumentsData {
  readonly documents: object
}

/**
 * A named export: what a hook writes for other hooks to read. A hook that
 * declares it in `reads` gets its value with `ctx.export(handle)`; `T` is
 * that value (for a per-document export, an object from document source to
 * value). Throws a `TypeError` if the name is malformed.
 */
export declare class Export<T = unknown> {
  constructor(name: string)
  readonly export: string
  /** Not present at run time: carries `T`. */
  readonly _type?: T
}

/** One core node kind per member: `Node.SECTION`, `Node.LIST_ITEM`, ... */
export declare const Node: {
  readonly [K in NodeConstant]: NodeKind<Lowercase<K>>
}
export declare function custom(kind: string): NodeKind<`custom:${string}`>
export declare function metadata(key: string): MetadataKey
export declare const ANY: AnyData
export declare const DOCUMENTS: DocumentsData

/** The core node kinds, upper-cased, as members of `Node`. */
type NodeConstant =
  | 'SECTION'
  | 'HEADING'
  | 'PARAGRAPH'
  | 'LIST'
  | 'LIST_ITEM'
  | 'BLOCK_QUOTE'
  | 'CODE_BLOCK'
  | 'TABLE'
  | 'TABLE_ROW'
  | 'TABLE_CELL'
  | 'THEMATIC_BREAK'
  | 'RAW'
  | 'TEXT'
  | 'EMPHASIS'
  | 'STRONG'
  | 'INLINE_CODE'
  | 'LINK'
  | 'IMAGE'
  | 'LINE_BREAK'
  | 'ADMONITION'
  | 'DEFINITION_LIST'
  | 'DEFINITION_TERM'
  | 'DEFINITION_DESCRIPTION'
  | 'FOOTNOTE_REFERENCE'
  | 'FOOTNOTE_DEFINITION'
  | 'MATH'
  | 'FIGURE'
  | 'CAPTION'
  | 'ANCHOR'
  | 'PENDING_REFERENCE'
  | 'OBJECT_TARGET'

/** Something a hook reads or writes. */
export type Data = NodeKind | MetadataKey | Export<any> | AnyData | DocumentsData

/** What every hook result may carry besides its own fields. */
interface HookExtras {
  diagnostics?: Diagnostic[]
  /** Source files the result depends on (paths relative to the source directory). */
  dependencies?: string[]
}

/** What a document hook that writes no node kind returns. */
export interface InspectResult extends HookExtras {
  /** Metadata to set on the document; a `null` value removes the key. */
  metadata?: Record<string, unknown>
  /** Values for the `Export`s it writes, by name. */
  exports?: Record<string, unknown>
  /** An inspect hook cannot change the tree: it returns no document, bare or under `document`. */
  document?: never
  children?: never
}

/** What a document hook that writes a node kind (or `ANY`) returns, besides a bare document. */
export interface RewriteResult extends HookExtras {
  document?: Document
  exports?: Record<string, unknown>
}

/** What a project hook returns. */
export interface ProjectResult extends HookExtras {
  exports?: Record<string, unknown>
  /** Documents it generates (it writes `DOCUMENTS`). */
  documents?: Document[]
  /** Files it writes. */
  files?: OutputFile[]
}

/** What a document hook receives. */
export interface HookDocumentParams {
  hook: string
  document: Document
}
/** What a project hook receives. */
export interface HookProjectParams {
  hook: string
}

/** Whether `W` (a hook's `writes`) holds a node kind or `ANY`: it is then a rewrite hook. */
type Rewrites<W extends readonly Data[]> = [Extract<W[number], NodeKind | AnyData>] extends [never] ? false : true

interface HookSpecBase {
  /** Unique within the plugin. */
  id: string
  stage: Stage
  /** What it reads; left out, anything. A document hook only gets documents containing a node kind it reads. */
  reads?: readonly Data[]
  /** Hooks it must run before or after, as `"<plugin>/<id>"` or `"<plugin>/*"`. */
  before?: readonly string[]
  after?: readonly string[]
}

/**
 * A hook's declaration. For a document hook, leave `writes` out, or list a
 * node kind or `ANY`, to rewrite documents; list only metadata and exports
 * to inspect them.
 */
export interface HookSpec<S extends Scope, W extends readonly Data[]> extends HookSpecBase {
  scope: S
  writes?: W
}

/** What a document hook's handler returns: a document (a rewrite hook) or `{ metadata, exports }`. */
export type DocumentHookResult<W extends readonly Data[]> = Rewrites<W> extends true
  ? Document | RewriteResult | null | undefined | void
  : InspectResult | null | undefined | void

/** What the declaration of a definition (a directive or a role) holds. */
export interface Definitions {
  /** `"custom:<kind>"`, or `{ name, override }` to replace another plugin's definition. */
  nodes?: Array<string | { name: string; override?: boolean }>
  /** Block directives: `{ name, required_arguments, ..., override }`, shaped like `DirectiveSyntax`. */
  directives?: Array<{ name: string; override?: boolean; [key: string]: unknown }>
  /** Inline roles: `{ name, override }`, shaped like `RoleSyntax`. */
  roles?: Array<{ name: string; override?: boolean; [key: string]: unknown }>
}
/** What the plugin defines, as reported to the host. */
export interface Defines {
  nodes?: Array<{ name: string; override?: boolean }>
  directives?: Array<{ name: string; override?: boolean; [key: string]: unknown }>
  roles?: Array<{ name: string; override?: boolean; [key: string]: unknown }>
}

export declare class Plugin {
  constructor(definition: PluginDefinition)
  readonly name: string
  readonly version: string
  readonly capabilities: Capabilities
  /**
   * Declares a hook. The handler's return type follows what the hook
   * writes: a document hook that writes no node kind (nor `ANY`) returns
   * `{ metadata?, exports? }`, one that does (or leaves `writes` out)
   * returns a document. Throws a `TypeError` on a malformed declaration.
   */
  hook<S extends Scope, const W extends readonly Data[] = readonly [typeof ANY]>(
    spec: HookSpec<S, W>,
    handler: (
      params: S extends 'document' ? HookDocumentParams : HookProjectParams,
      ctx: Context,
    ) => MaybePromise<S extends 'document' ? DocumentHookResult<W> : ProjectResult | null | undefined | void>,
  ): this
  /** Declares what the plugin defines: node kinds, directives and roles. */
  defines(definitions: Definitions): this
  /** Runs the plugin until the host is done with it. */
  serve(): Promise<void>
}

export declare function definePlugin(definition: PluginDefinition): Plugin

/** Protocol version spoken by this package. */
export declare const PROTOCOL_VERSION: string

/**
 * Write lsdocs plugins in JavaScript or TypeScript. See index.js for an
 * example. Types follow the protocol schemas in `schema/`.
 */

/** A byte range in the text of a file (end exclusive). */
export interface Span {
  start: number
  end: number
  /**
   * The file: its index in the document's `sources`, for content from
   * another file than the document's own.
   */
  source?: number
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
  | ({
      type: 'code_block'
      language?: string
      info?: string
      value: string
      /**
       * The code again as inline nodes, if there is more than text in it,
       * such as links. Change it along with `value`, or remove it; a hook
       * that changes text in general leaves both alone.
       */
      children?: Node[]
    } & NodeBase)
  | ({ type: 'table'; align?: Array<'none' | 'left' | 'center' | 'right'> } & Parent)
  | ({ type: 'table_row'; header?: boolean } & Parent)
  | ({ type: 'table_cell'; colspan?: number; rowspan?: number; header?: boolean } & Parent)
  | ({ type: 'thematic_break' } & NodeBase)
  | ({ type: 'raw'; format: string; value: string } & NodeBase)
  | ({ type: 'text'; value: string } & NodeBase)
  | ({ type: 'emphasis' } & Parent)
  | ({ type: 'strong' } & Parent)
  | ({ type: 'subscript' } & Parent)
  | ({ type: 'superscript' } & Parent)
  | ({ type: 'inline_code'; value: string } & NodeBase)
  | ({ type: 'link'; url: string; title?: string; target?: LinkTarget } & Parent)
  | ({
      type: 'image'
      url: string
      alt?: string
      title?: string
      width?: string
      height?: string
      align?: 'left' | 'center' | 'right' | 'top' | 'middle' | 'bottom'
    } & NodeBase)
  | ({ type: 'line_break' } & NodeBase)
  | ({ type: 'admonition'; kind: string; title?: string; collapsible?: 'open' | 'closed' } & Parent)
  | ({ type: 'definition_list' } & Parent)
  | ({ type: 'definition_term' } & Parent)
  | ({ type: 'definition_description' } & Parent)
  | ({ type: 'footnote_reference'; label: string } & NodeBase)
  | ({ type: 'footnote_definition'; label: string } & Parent)
  | ({ type: 'math'; value: string; display?: boolean } & NodeBase)
  | ({
      type: 'figure'
      id?: string
      width?: string
      align?: 'none' | 'left' | 'center' | 'right'
    } & Parent)
  | ({ type: 'caption' } & Parent)
  | ({ type: 'anchor'; id: string } & NodeBase)
  | ({
      type: 'pending_reference'
      domain: string
      role: string
      target: string
      scope?: string[]
      /** Whether the author gave a title; if not, a resolver may replace `children`. */
      explicit?: boolean
      /** Whether it may well have no target: it is not reported then. */
      optional?: boolean
      attrs?: Record<string, unknown>
    } & Parent)
  | ({
      type: 'object_target'
      id: string
      domain: string
      kind: string
      name: string
      display?: string
    } & NodeBase)
  | ({ type: 'custom'; kind: string; attrs?: Record<string, unknown> } & Parent)
  | ({
      type: 'directive'
      name: string
      argument?: string
      options?: Record<string, unknown>
      content?: string
    } & Parent)
  | ({ type: 'role'; name: string; text: string } & Parent)

/**
 * Where a cross-reference link points inside the site: a document (source
 * path) and/or an anchor, or an unresolved `label`.
 */
export interface LinkTarget {
  document?: string
  anchor?: string
  label?: string
  /** An external URL the reference resolved to (e.g. through an inventory). */
  url?: string
}

/** A parsed source document. */
export interface Document {
  source: string
  /**
   * The other files that parts of the content come from (see
   * `Span.source`). A hook that returns the document keeps them, and only
   * adds to the end.
   */
  sources?: string[]
  metadata?: Record<string, unknown>
  children: Node[]
}

export interface Diagnostic {
  severity: 'error' | 'warning' | 'info' | 'hint'
  message: string
  source?: string
  /** Where in `source`, or in the file `span.source` names. */
  span?: Span
  code?: string
  /** Ways to fix it, the preferred first. */
  fixes?: Fix[]
  /** A linter's finding: never counted as a build warning or error. */
  lint?: boolean
}

export interface Fix {
  message: string
  edits: { span: Omit<Span, 'source'>; text: string }[]
  /** Whether it keeps the meaning, so tools may apply it without asking. */
  safe?: boolean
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
   * The entries of a collection the running hook (or the renderer)
   * declares in its `reads`, in the host's order. Throws if it is not
   * declared or was not delivered.
   */
  entries<T>(handle: Collection<T> | string): Array<Entry<T>>
  /**
   * Whether no configured plugin reads a collection this plugin writes:
   * the host drops its entries, so the work can be skipped.
   */
  isUnread(handle: Collection<any> | string): boolean
  /** The format of the request. Throws in a hook that does not list `FORMAT` in its `reads`. */
  readonly format: FormatInfo
  /** For a renderer: the files that what plugins drew on the page names. */
  readonly drawnFiles: FileEntry[]
  /** The plugin's stash: its directory for files it makes. */
  readonly stash: Stash
}

/** An entry of a collection, stamped by the host. */
export interface Entry<T = unknown> {
  /** The plugin that wrote it. */
  from: string
  /** The document it was written for, if a document hook wrote it. */
  source?: string
  value: T
}

/** The plugin's directory for files it makes during the build. */
export interface Stash {
  /** The directory, or null if the session has none. */
  readonly dir: string | null
  /** Writes `data` to `path` (relative, inside the stash); returns the file content naming it. */
  write(path: string, data: string | Uint8Array): FileContent
  /** The bytes of a file entry's content. */
  read(file: FileContent): Buffer
}

export interface ParseParams {
  source: string
  text: string
  /** Present when `text` is a piece of a document: return its nodes as `document.children`. */
  fragment?: { context?: 'block' | 'inline'; dialect_preset?: string }
  /**
   * Where `text` really comes from, for diagnostics: its file and byte
   * offset in it, or, if it is not one piece of the file, the `spans` of
   * the text and those of the file they come from.
   */
  origin?: { source: string; offset?: number; spans?: Array<{ text: Span; source: Span }> }
}
export interface ParseResult {
  document: Document
  diagnostics?: Diagnostic[]
}
/** An output format, as a request names the one it is for. */
export interface FormatInfo {
  /** Its name, e.g. `"pdf"`. */
  name: string
  /** What its text is written in, e.g. `"typst"`: the `format` of `raw` nodes it shows. */
  markup: string
}
/** A format a plugin renders. */
export interface RenderFormat {
  /** Its name, as `lsdocs build --format` takes it. */
  name: string
  /** What its text is written in; its name if left out. */
  markup?: string
  /** Whether its files go to a directory of their own. */
  separate?: boolean
  /** `false` if a document does not become a file of its own. */
  pages?: boolean
}
export interface RenderParams {
  document: Document
  format: FormatInfo
}
/** What the handler of a drawing receives. */
export interface DrawParams {
  node: Extract<Node, { type: 'custom' }>
  format: FormatInfo
  /** The path of the document the node is in. */
  source: string
}
/** What stands for a node: strings in the format's markup, and nodes the renderer draws. */
export type DrawnNodes = Array<string | Node>
/** What the handler of a drawing returns, in full. */
export interface DrawResult {
  nodes?: DrawnNodes | null
  /** Files that the nodes name by their paths. */
  files?: FileEntry[]
  diagnostics?: Diagnostic[]
  /** Files it read: the page is rendered again when they change. */
  dependencies?: string[]
}
export interface RenderResult {
  /** Omitted for a format with `pages: false`, which has only `entries`. */
  output?: string | Uint8Array
  extension?: string
  diagnostics?: Diagnostic[]
  /** Files it read: the page is rendered again when they change. */
  dependencies?: string[]
  /** Values for the collections the renderer writes, by name. */
  entries?: Record<string, unknown[]>
}
/** A page written by the render phase, as in the `pages` collection. */
export interface RenderedPage {
  source: string
  /** Output path, relative to the output directory. */
  path: string
  metadata: Record<string, unknown>
}
/** A file's content: bytes, or a file in the writer's stash. */
export type FileContent = { bytes: Uint8Array | number[] } | { stash: string }
/** A file to write into the site, as in the `files` collection. */
export interface FileEntry {
  /** Output path, relative to the output directory. */
  path: string
  content: FileContent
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
  parse?: {
    extensions: string[]
    /** The directives the format builds in, shaped like `DirectiveSyntax`. */
    directives?: DirectiveDeclaration[]
    /** The roles the format builds in, shaped like `RoleSyntax`. */
    roles?: RoleDeclaration[]
    handler: Handler<ParseParams, ParseResult | Document>
  }
  render?: {
    /** The formats it writes, each its name or a `RenderFormat`. */
    formats: Array<string | RenderFormat>
    /** The collections it reads, complete before it renders (`ctx.entries`). */
    reads?: readonly Collection<any>[]
    /** The collections it adds entries to (a result's `entries`). */
    writes?: readonly Collection<any>[]
    /**
     * The kinds (`"custom:button"`) it draws itself, though their plugins
     * do too. What plugins draw otherwise stands in the place of their nodes.
     */
    draws?: string[]
    handler: Handler<RenderParams, RenderResult | string | Uint8Array>
  }
}

/** A piece of data a hook reads or writes, as declared to the host. */
export type DataItem =
  | { node: string }
  | { directive: string }
  | { role: string }
  | { metadata: string }
  | { collection: { name: string; shape: Shape } }
  | { documents: object }

/**
 * The shape of a collection's entries, as JSON: a named type, or a list,
 * map, record (a field `{ optional: shape }` may be missing or null) or
 * enum.
 */
export type Shape =
  | 'string'
  | 'integer'
  | 'float'
  | 'boolean'
  | 'any'
  | 'file'
  | 'output-path'
  | 'source'
  | 'target'
  | 'inline'
  | 'blocks'
  | { list: Shape }
  | { map: Shape }
  | { record: Record<string, Shape | { optional: Shape }> }
  | { enum: string[] }

/** A hook as the plugin declares it to the host. */
export interface HookDeclaration {
  id: string
  scope: Scope
  stage: Stage
  /** Its order within its stage, lower first; absent means 500. */
  priority?: number
  reads: DataItem[]
  writes: DataItem[]
}

export interface Capabilities {
  parse?: { extensions: string[]; builtins?: { directives?: unknown[]; roles?: unknown[] } }
  render?: { formats: string[]; reads?: DataItem[]; writes?: DataItem[] }
  hooks?: HookDeclaration[]
  defines?: Defines
  max_concurrency?: number
  cache?: string
  commands?: CommandSpec[]
}

/** A command the plugin offers. */
export interface CommandSpec {
  name: string
  summary: string
  /** Whether lsdocs runs it for each of several plugins that offer it. */
  each?: boolean
}

/** What a hook runs on. */
export type Scope = 'document' | 'project'
export declare const Scope: { readonly DOCUMENT: 'document'; readonly PROJECT: 'project' }

/** The phase of the build a hook runs in; stages run in this order. */
export type Stage = 'generate' | 'draft' | 'edit' | 'layout' | 'index' | 'audit'
export declare const Stage: {
  /** Bring pages into being; every later stage sees every page. */
  readonly GENERATE: 'generate'
  /** Bring in content: expand placeholders. */
  readonly DRAFT: 'draft'
  /** Check references and turn them into links. */
  readonly EDIT: 'edit'
  /** Presentation on the final tree: toc, nav, highlighting. */
  readonly LAYOUT: 'layout'
  /** After render: project files that point into every page. */
  readonly INDEX: 'index'
  /** After index: checks on what goes out. */
  readonly AUDIT: 'audit'
}

/** Named hook priorities: a hook's order within its stage, lower first (any number from 0 to 999). */
export declare const Priority: {
  /** Before nearly everything else in the stage. */
  readonly FIRST: 100
  /** Rewriting content others read. */
  readonly EARLY: 300
  /** The default. */
  readonly NORMAL: 500
  /** Reading what the earlier hooks produced. */
  readonly LATE: 700
  /** After nearly everything else in the stage. */
  readonly LAST: 900
}

/** A node kind in a hook's `reads` or `writes`. */
export interface NodeKind<K extends string = string> {
  readonly node: K
}
/** A directive's node, in a hook's `reads` or `writes`. */
export interface DirectiveItem {
  readonly directive: string
}
/** A role's node, in a hook's `reads` or `writes`. */
export interface RoleItem {
  readonly role: string
}
/** A metadata key in a hook's `reads` or `writes`. */
export interface MetadataKey {
  readonly metadata: string
}
/** The set of documents itself, in a hook's `reads` or `writes`. */
export interface DocumentsData {
  readonly documents: object
}

/**
 * A named collection: entries hooks write for others to read, each fitting
 * `shape`. A hook that declares it in `reads` gets its entries with
 * `ctx.entries(handle)`; `T` is an entry's value. Throws a `TypeError` if
 * the name is malformed.
 */
export declare class Collection<T = unknown> {
  constructor(name: string, shape?: Shape)
  readonly collection: { readonly name: string; readonly shape: Shape }
  /** Not present at run time: carries `T`. */
  readonly _type?: T
}

/** One core node kind per member: `Node.SECTION`, `Node.LIST_ITEM`, ... */
export declare const Node: {
  readonly [K in NodeConstant]: NodeKind<Lowercase<K>>
}
export declare function custom(kind: string): NodeKind<`custom:${string}`>
export declare function directive(name: string): DirectiveItem
export declare function role(name: string): RoleItem
export declare function metadata(key: string): MetadataKey
/** Every node kind: as a write, the hook may change any node. */
export declare const ALL_NODES: NodeKind<'*'>
export declare const DOCUMENTS: DocumentsData
/** The host's collection of rendered pages. */
export declare const PAGES: Collection<RenderedPage>
/** The host's collection of files to write into the site. */
export declare const FILES: Collection<FileEntry>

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
export type Data = NodeKind | DirectiveItem | RoleItem | MetadataKey | Collection<any> | DocumentsData

/** What every hook result may carry besides its own fields. */
interface HookExtras {
  diagnostics?: Diagnostic[]
  /**
   * Files the result depends on, or directories for the list of what is
   * directly in them (absolute paths, or relative to the project directory).
   */
  dependencies?: string[]
}

/** What a document hook that writes no node kind returns. */
export interface InspectResult extends HookExtras {
  /** Metadata to set on the document; a `null` value removes the key. */
  metadata?: Record<string, unknown>
  /** Values for the `Collection`s it writes, by name. */
  entries?: Record<string, unknown[]>
  /** An inspect hook cannot change the tree: it returns no document, bare or under `document`. */
  document?: never
  children?: never
}

/** What a document hook that writes a node kind returns, besides a bare document. */
export interface RewriteResult extends HookExtras {
  document?: Document
  entries?: Record<string, unknown[]>
}

/** What a project hook returns. */
export interface ProjectResult extends HookExtras {
  /** Values for the `Collection`s it writes (`FILES` for files), by name. */
  entries?: Record<string, unknown[]>
  /** Documents it generates (it writes `DOCUMENTS`). */
  documents?: Document[]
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

/** Whether `W` (a hook's `writes`) holds a node kind: it is then a rewrite hook. */
type Rewrites<W extends readonly Data[]> = [Extract<W[number], NodeKind | DirectiveItem | RoleItem>] extends [never]
  ? false
  : true

interface HookSpecBase {
  /** Unique within the plugin. */
  id: string
  stage: Stage
  /** What it reads (`[]` for nothing). A document hook only gets documents containing a node kind it reads. */
  reads: readonly Data[]
  /** The formats it runs for; every one if left out. */
  formats?: string[]
  /** Its order within its stage, lower first (see `Priority`); default 500. */
  priority?: number
}

/**
 * A hook's declaration. For a document hook, list a node kind in `writes`
 * to rewrite documents; list only metadata and collections to inspect
 * them.
 */
export interface HookSpec<S extends Scope, W extends readonly Data[]> extends HookSpecBase {
  scope: S
  /** What it writes (`[]` for nothing). */
  writes: W
}

/** What a document hook's handler returns: a document (a rewrite hook) or `{ metadata, entries }`. */
export type DocumentHookResult<W extends readonly Data[]> = Rewrites<W> extends true
  ? Document | RewriteResult | null | undefined | void
  : InspectResult | null | undefined | void

/** What a directive option takes: the bare kind, or the kind with a description. */
export type OptionDeclaration =
  | OptionKind
  | { kind: OptionKind; /** What it does, in Markdown (editors show it). */ description?: string }
/** `"flag"` (no value), `"value"` (may be empty) or `"required"` (a value). */
export type OptionKind = 'flag' | 'value' | 'required'
/** A directive, shaped like the protocol's `DirectiveSyntax`. */
export interface DirectiveDeclaration {
  name: string
  /** What it does, in Markdown: shown in editors' completion menus and on hover. */
  description?: string
  options?: Record<string, OptionDeclaration>
  [key: string]: unknown
}
/** A role, shaped like the protocol's `RoleSyntax`. */
export interface RoleDeclaration {
  name: string
  /** What it does, in Markdown: shown in editors' completion menus and on hover. */
  description?: string
  [key: string]: unknown
}

/** What the declaration of a definition (a directive or a role) holds. */
export interface Definitions {
  /** `"custom:<kind>"`, or `{ name, override }` to replace another plugin's definition. */
  nodes?: Array<string | { name: string; override?: boolean }>
  /** Block directives: `{ name, required_arguments, ..., override }`, shaped like `DirectiveSyntax`. */
  directives?: Array<DirectiveDeclaration & { override?: boolean }>
  /** Inline roles: `{ name, override }`, shaped like `RoleSyntax`. */
  roles?: Array<RoleDeclaration & { override?: boolean }>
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
   * writes: a document hook that writes no node kind returns
   * `{ metadata?, entries? }`, one that does returns a document. Throws a
   * `TypeError` on a malformed declaration (`reads` or `writes` missing).
   */
  hook<S extends Scope, const W extends readonly Data[]>(
    spec: HookSpec<S, W>,
    handler: (
      params: S extends 'document' ? HookDocumentParams : HookProjectParams,
      ctx: Context,
    ) => MaybePromise<S extends 'document' ? DocumentHookResult<W> : ProjectResult | null | undefined | void>,
  ): this
  /**
   * Says how the kind `custom:<kind>`, which the plugin defines, looks in
   * `markups` (`"html"`, `"latex"`, `"typst"`), for every renderer that
   * writes one of them. The handler returns what stands for the node, or
   * nothing if it does not draw this one.
   */
  draw(
    spec: { kind: string; markups: string[] },
    handler: Handler<DrawParams, DrawnNodes | DrawResult | null | undefined | void>,
  ): this
  /** Declares what the plugin defines: node kinds, directives and roles. */
  defines(definitions: Definitions): this
  /**
   * Declares a command, run as `lsdocs <name> [args...]` or
   * `<program> <name> [args...]`; the handler returns the exit code. Throws
   * a `TypeError` on an invalid or repeated name.
   *
   * `each` is for a command about the plugin's own part of a project, such
   * as the fonts of its output: if more than one plugin offers the command
   * and all of them set it, lsdocs runs it for each of them.
   */
  command(
    name: string,
    summary: string,
    handler: (args: string[], cwd: string, ctx: Context) => MaybePromise<number | void>,
    options?: { each?: boolean },
  ): this
  /** Runs the plugin until the host is done with it. */
  serve(): Promise<void>
  /** The program's command line over `process.argv.slice(2)`; sets `process.exitCode`. */
  main(): Promise<void>
}

export declare function definePlugin(definition: PluginDefinition): Plugin

/** Protocol version spoken by this package. */
export declare const PROTOCOL_VERSION: string

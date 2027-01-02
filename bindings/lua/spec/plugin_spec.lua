-- The plugin API, exercised in-process through lsdocs_plugin.call (the
-- Lua counterpart of the Python package's tests/test_plugin.py). Each
-- spec file returns a table of test functions, run by tests/specs.rs.
local lsdocs = require("lsdocs_plugin")
local Scope, Stage, Node = lsdocs.Scope, lsdocs.Stage, lsdocs.Node

-- Deep equality of plain values, with a path to the first difference.
local function diff(a, b, path)
  if type(a) ~= type(b) then
    return path .. ": " .. type(a) .. " vs " .. type(b)
  end
  if type(a) ~= "table" then
    if a ~= b then
      return path .. ": " .. tostring(a) .. " vs " .. tostring(b)
    end
    return nil
  end
  for k, v in pairs(a) do
    local d = diff(v, b[k], path .. "." .. tostring(k))
    if d then
      return d
    end
  end
  for k, v in pairs(b) do
    if a[k] == nil then
      return path .. "." .. tostring(k) .. ": missing, expected " .. tostring(v)
    end
  end
  return nil
end

local function same(actual, expected, what)
  local d = diff(actual, expected, what)
  if d then
    error(d, 2)
  end
end

-- `fn` raises an error whose message contains `needle`.
local function raises(fn, needle)
  local ok, err = pcall(fn)
  if ok then
    error("expected an error containing " .. needle, 2)
  end
  if not tostring(err):find(needle, 1, true) then
    error("error " .. tostring(err) .. " does not contain " .. needle, 2)
  end
end

local function text(value)
  return { type = "text", value = value }
end

local function doc(...)
  local children = {}
  for i, line in ipairs({ ... }) do
    children[i] = text(line)
  end
  return { source = "a.txt", children = children }
end

-- Adds the rewrite hook `t` (it may change any node) running `f`.
local function rewriting(plugin, f)
  plugin:hook({
    id = "t",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = {},
    writes = { lsdocs.ALL_NODES },
  }, f)
  return plugin
end

-- Runs the hook `t` on `document`.
local function run_t(plugin, document, options)
  return lsdocs.call(plugin, "hook/document", { hook = "t", document = document }, options)
end

local function make_plugin()
  local plugin = lsdocs.plugin("sample", "1.2.3")

  plugin:parse({ "txt" }, function(params)
    -- Bare document shorthand, without `source`.
    local children = {}
    for line in params.text:gmatch("[^\n]+") do
      children[#children + 1] = text(line)
    end
    return { children = children }
  end)

  local counts = lsdocs.Collection("counts", { record = { n = "integer" } })
  plugin:hook({
    id = "count",
    scope = Scope.DOCUMENT,
    stage = Stage.DRAFT,
    reads = {},
    writes = { counts },
  }, function(params)
    return { entries = { counts = { { n = #params.document.children } } } }
  end)

  plugin:hook({
    id = "shout",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = { Node.TEXT, counts },
    writes = { Node.TEXT },
  }, function(params, ctx)
    ctx:info("shouting with " .. ctx:entries(counts)[1].value.n)
    local d = params.document
    for _, node in ipairs(d.children) do
      node.value = node.value:upper()
    end
    return { document = d, diagnostics = { { severity = "hint", message = "shouted" } } }
  end)

  plugin:render({ "txt", "bin" }, function(params, ctx)
    local lines = {}
    for i, node in ipairs(params.document.children) do
      lines[i] = node.value
    end
    local joined = table.concat(lines, "\n")
    if params.format.name == "bin" then
      -- Not UTF-8: sent as bytes.
      return { output = joined .. "\0\255", extension = "dat" }
    end
    return (ctx.site.title or "") .. ": " .. joined
  end)

  return plugin
end

local tests = {}

local function hook_ids(plugin)
  local ids = {}
  for i, hook in ipairs(plugin:capabilities().hooks or {}) do
    ids[i] = hook.id
  end
  return ids
end

function tests.capabilities_follow_the_handlers()
  local plugin = make_plugin()
  same(hook_ids(plugin), { "count", "shout" }, "hooks")
  local capabilities = plugin:capabilities()
  capabilities.hooks = nil
  same(capabilities, {
    parse = { extensions = { "txt" } },
    render = { formats = { { name = "txt" }, { name = "bin" } } },
    max_concurrency = 1,
  }, "capabilities")
  same(lsdocs.plugin("empty"):capabilities(), { max_concurrency = 1 }, "empty")
end

function tests.initialize()
  local result = lsdocs.call(make_plugin(), "initialize")
  same(result.protocol_version, lsdocs.PROTOCOL_VERSION, "protocol_version")
  same(result.plugin, { name = "sample", version = "1.2.3" }, "plugin")
end

function tests.parse_shorthand_fills_in_the_document()
  local result, events =
    lsdocs.call(make_plugin(), "parse", { source = "notes/a.txt", text = "one\ntwo" })
  same(result.document.source, "notes/a.txt", "source")
  same(result.document.children, { text("one"), text("two") }, "children")
  same(events, {}, "events")
end

function tests.inspect_then_rewrite()
  local plugin = make_plugin()
  local counted = lsdocs.call(plugin, "hook/document", { hook = "count", document = doc("a", "b") })
  same(counted, { entries = { counts = { { n = 2 } } } }, "counted")

  local result, events = lsdocs.call(
    plugin,
    "hook/document",
    { hook = "shout", document = doc("a", "b") },
    { collections = { counts = { { source = "a.txt", value = { n = 2 } } } } }
  )
  same(result.document.children, { text("A"), text("B") }, "children")
  same(result.diagnostics, { { severity = "hint", message = "shouted" } }, "diagnostics")
  same(events, { { kind = "log", level = "info", message = "shouting with 2" } }, "events")
end

function tests.render_strings_and_bytes()
  local plugin = make_plugin()
  local result = lsdocs.call(
    plugin,
    "render",
    { document = doc("hi"), format = "txt" },
    { site = { title = "Site" } }
  )
  same(result, { output = "Site: hi", extension = "txt" }, "txt")
  result = lsdocs.call(plugin, "render", { document = doc("hi"), format = "bin" })
  same(result, { output = "hi\0\255", extension = "dat" }, "bin")
end

-- A fresh directory for a stash (the specs run with the working directory
-- at the crate).
local function stash_dir(name)
  local dir = "../../target/lsdocs-lua-stash-" .. name
  os.execute('rm -rf "' .. dir .. '"')
  return dir
end

function tests.a_project_hook_writes_files_from_pages()
  local plugin = make_plugin()
  plugin:hook({
    id = "files",
    scope = Scope.PROJECT,
    stage = Stage.INDEX,
    reads = { lsdocs.PAGES },
    writes = { lsdocs.FILES },
  }, function(_, ctx)
    local paths = {}
    for i, entry in ipairs(ctx:entries(lsdocs.PAGES)) do
      paths[i] = entry.value.path
    end
    -- File content is bytes, or a file in the stash.
    return {
      entries = {
        files = {
          {
            path = "index.txt",
            content = ctx.stash:write("lists/index.txt", table.concat(paths, "\n")),
          },
          { path = "raw.bin", content = { bytes = lsdocs.bytes("\0\255") } },
        },
      },
    }
  end)
  same(hook_ids(plugin), { "count", "shout", "files" }, "files hook")
  local pages = {}
  for i, n in ipairs({ "a", "b" }) do
    pages[i] = {
      from = "lsdocs",
      value = { source = n .. ".txt", path = n .. ".html", metadata = lsdocs.object() },
    }
  end
  local stash = stash_dir("files")
  local result = lsdocs.call(
    plugin,
    "hook/project",
    { hook = "files" },
    { collections = { pages = pages }, stash = stash }
  )
  same(result, {
    entries = {
      files = {
        { path = "index.txt", content = { stash = "lists/index.txt" } },
        { path = "raw.bin", content = { bytes = { 0, 255 } } },
      },
    },
  }, "files")
  local f = assert(io.open(stash .. "/lists/index.txt", "rb"))
  same(f:read("a"), "a.html\nb.html", "stash file")
  f:close()
end

function tests.stash_paths_stay_inside_and_is_unread_is_false_before_initialized()
  local plugin = lsdocs.plugin("p")
  local counts = lsdocs.Collection("counts", "integer")
  local stash = stash_dir("inside")
  plugin:hook({
    id = "t",
    scope = Scope.PROJECT,
    stage = Stage.INDEX,
    reads = {},
    writes = { counts },
  }, function(_, ctx)
    same(ctx.stash.dir, stash, "dir")
    same(ctx.stash:read(ctx.stash:write("a.txt", "x")), "x", "read back")
    same(ctx:is_unread(counts), false, "is_unread")
    same(ctx:is_unread("counts"), false, "is_unread by name")
    ctx.stash:write("../escape.txt", "x")
  end)
  raises(function()
    lsdocs.call(plugin, "hook/project", { hook = "t" }, { stash = stash })
  end, "not a relative path inside the stash")
end

function tests.collections_round_trip_through_run()
  local plugin = lsdocs.plugin("t", "0.1.0")
  local shape = { record = { n = "integer" } }
  plugin:hook({
    id = "count",
    scope = Scope.DOCUMENT,
    stage = Stage.EDIT,
    reads = {},
    writes = { { collection = { name = "counts", shape = shape } } },
  }, function(params)
    return { entries = { counts = { { n = #params.document.children } } } }
  end)
  plugin:hook({
    id = "sum",
    scope = Scope.PROJECT,
    stage = Stage.EDIT,
    reads = { { collection = { name = "counts", shape = shape } } },
    writes = {},
  }, function(_, ctx)
    local n = 0
    for _, e in ipairs(ctx:entries("counts")) do
      n = n + e.value.n
    end
    return { diagnostics = { { severity = "info", message = tostring(n) } } }
  end)
  local a = { source = "a.md", children = { text("x"), text("y") } }
  local b = { source = "b.md", children = { text("x"), text("y"), text("z") } }
  local run = lsdocs.run(plugin, { a, b })
  same(run.diagnostics[#run.diagnostics].message, "5", "sum")
  same(run.collections.counts[2], { from = "t", source = "b.md", value = { n = 3 } }, "entry")
  same(run.documents[2].source, "b.md", "documents")
end

function tests.missing_reads_or_writes_is_an_error_naming_the_hook()
  local plugin = lsdocs.plugin("p")
  raises(function()
    plugin:hook(
      { id = "toc", scope = Scope.DOCUMENT, stage = Stage.LAYOUT, reads = { Node.HEADING } },
      function() end
    )
  end, "hook `toc` must declare `writes`")
  raises(function()
    plugin:hook(
      { id = "toc", scope = Scope.DOCUMENT, stage = Stage.LAYOUT, writes = {} },
      function() end
    )
  end, "hook `toc` must declare `reads`")
end

function tests.renderers_read_and_write_collections()
  local plugin = lsdocs.plugin("r")
  local words = lsdocs.Collection("words", "integer")
  plugin:render({ "txt" }, function(_, ctx)
    local n = #ctx:entries(lsdocs.PAGES)
    return { output = n .. " pages", entries = { words = { n } } }
  end, { reads = { lsdocs.PAGES }, writes = { words } })
  local render = plugin:capabilities().render
  same(render.reads[1].collection.name, "pages", "reads")
  same(render.writes, { words }, "writes")
  local result = lsdocs.call(
    plugin,
    "render",
    { document = doc(), format = "txt" },
    { collections = { pages = {} } }
  )
  same(result, { output = "0 pages", extension = "txt", entries = { words = { 0 } } }, "render")
  raises(function()
    plugin:render({ "txt" }, function() end, { reads = { Node.TEXT } })
  end, "collection")
end

function tests.parsers_declare_builtins()
  local plugin = lsdocs.plugin("rst")
  plugin:parse({ "rst" }, function()
    return { children = {} }
  end, { directives = { { name = "note", content = "blocks" } }, roles = { { name = "ref" } } })
  same(plugin:capabilities().parse.builtins, {
    directives = { { name = "note", content = "blocks" } },
    roles = { { name = "ref" } },
  }, "builtins")
end

function tests.context_settings_progress_and_diagnostics()
  local plugin = lsdocs.plugin("ctx")
  rewriting(plugin, function(params, ctx)
    ctx:progress("halfway", 50)
    ctx:diagnostic({ severity = "warning", message = "careful", code = "x" })
    ctx:log("debug", "depth=" .. ctx.settings.depth .. " name=" .. ctx.config.name)
    return params.document
  end)
  local _, events =
    run_t(plugin, doc(), { settings = { depth = 2 }, config = { dir = "/c", name = "t" } })
  same(events, {
    { kind = "progress", message = "halfway", percentage = 50 },
    {
      kind = "diagnostics",
      diagnostics = { { severity = "warning", message = "careful", code = "x" } },
    },
    { kind = "log", level = "debug", message = "depth=2 name=t" },
  }, "events")
end

function tests.errors_carry_their_traceback()
  local plugin = lsdocs.plugin("broken")
  rewriting(plugin, function()
    error("no good")
  end)
  local ok, err = pcall(run_t, plugin, doc())
  same(ok, false, "fails")
  err = tostring(err)
  same(err:find("no good", 1, true) ~= nil, true, "message: " .. err)
  same(err:find("traceback", 1, true) ~= nil, true, "traceback: " .. err)
end

function tests.invalid_results_are_reported()
  local plugin = lsdocs.plugin("bad")
  rewriting(plugin, function()
    return { document = "not a document" }
  end)
  raises(function()
    run_t(plugin, doc())
  end, "hook `t` returned an invalid document")
end

function tests.unsupported_values_are_rejected()
  local plugin = lsdocs.plugin("bad")
  rewriting(plugin, function()
    return { document = print }
  end)
  raises(function()
    run_t(plugin, doc())
  end, "cannot send a function to lsdocs")
end

function tests.mixed_tables_are_rejected()
  local plugin = lsdocs.plugin("bad")
  rewriting(plugin, function(params)
    -- selene: allow(mixed_table)
    params.document.metadata = { 1, 2, x = 3 }
    return params.document
  end)
  raises(function()
    run_t(plugin, doc())
  end, "keys must be strings")
end

function tests.bad_log_level()
  local plugin = lsdocs.plugin("bad")
  rewriting(plugin, function(_, ctx)
    ctx:log("loud", "x")
  end)
  raises(function()
    run_t(plugin, doc())
  end, 'unknown log level "loud"')
end

function tests.empty_tables_lists_objects_and_null()
  local plugin = lsdocs.plugin("shapes")
  rewriting(plugin, function(params)
    local d = params.document
    -- An empty table is a list, except as `metadata`; object() marks a map.
    d.children = { { type = "paragraph", children = {} } }
    d.metadata = {}
    d.metadata.empty_map = lsdocs.object()
    d.metadata.empty_list = {}
    d.metadata.nothing = lsdocs.null
    -- A number with no fraction is an integer (LuaJIT has no integers).
    d.metadata.two = 2.0
    return d
  end)
  local result = run_t(plugin, doc("x"))
  same(#result.document.children[1].children, 0, "children")
  same(next(result.document.metadata.empty_map), nil, "empty map")
  same(result.document.metadata.nothing, nil, "null is nil coming back")
  -- Lua 5.4 prints a float as "2.0"; an integer (or any LuaJIT number) as "2".
  same(tostring(result.document.metadata.two), "2", "integer")
end

function tests.config_files_are_read_at_initialize()
  -- The specs run with the working directory at the crate.
  local plugin =
    lsdocs.plugin("cfg", "1.0", { config_files = { "{name}/settings.toml", "{name}/x.ini" } })
  local seen
  plugin:hook({
    id = "t",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = { Node.TEXT },
    writes = { Node.TEXT },
  }, function(params, ctx)
    seen = ctx.settings
    return params.document
  end)
  local config = { dir = "spec", name = "fixtures" }
  local result = lsdocs.call(plugin, "initialize", {}, { config = config })
  same(result.config_files, { "fixtures/settings.toml", "fixtures/x.ini" }, "config_files")
  run_t(plugin, doc(), { config = config })
  -- A missing file is nil.
  same(seen, { ["fixtures/settings.toml"] = "depth = 4\n" }, "settings")
end

-- ---- hooks ----

function tests.a_hook_declaration_is_sent()
  local plugin = lsdocs.plugin("p", "0.1.0")
  plugin:hook({
    id = "toc",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = { Node.SECTION, Node.HEADING },
    writes = { lsdocs.metadata("toc") },
  }, function()
    return { metadata = { toc = {} } }
  end)
  same(plugin:capabilities().hooks, {
    {
      id = "toc",
      scope = "document",
      stage = "layout",
      reads = { { node = "section" }, { node = "heading" } },
      writes = { { metadata = "toc" } },
    },
  }, "hooks")
end

function tests.every_kind_of_data_and_ordering_is_declared()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "all",
    scope = Scope.PROJECT,
    stage = Stage.INDEX,
    reads = {
      lsdocs.custom("mermaid"),
      lsdocs.directive("note"),
      lsdocs.role("py:*"),
      lsdocs.Collection("toc", { list = "string" }),
      lsdocs.ALL_NODES,
    },
    writes = { lsdocs.DOCUMENTS },
    priority = lsdocs.Priority.LATE,
  }, function() end)
  plugin:hook(
    { id = "open", scope = Scope.DOCUMENT, stage = Stage.DRAFT, reads = {}, writes = {} },
    function() end
  )
  local hooks = plugin:capabilities().hooks
  -- `documents` is a map, though empty.
  same(hooks[1], {
    id = "all",
    scope = "project",
    stage = "index",
    reads = {
      { node = "custom:mermaid" },
      { directive = "note" },
      { role = "py:*" },
      { collection = { name = "toc", shape = { list = "string" } } },
      { node = "*" },
    },
    writes = { { documents = {} } },
    priority = 700,
  }, "all")
  -- Empty lists: it reads and writes nothing.
  same(
    hooks[2],
    { id = "open", scope = "document", stage = "draft", reads = {}, writes = {} },
    "open"
  )
end

function tests.priority_and_the_generate_stage()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "g",
    scope = Scope.PROJECT,
    stage = Stage.GENERATE,
    priority = lsdocs.Priority.EARLY,
    reads = {},
    writes = { lsdocs.DOCUMENTS },
  }, function() end)
  local g = plugin:capabilities().hooks[1]
  same({ g.stage, g.priority }, { "generate", 300 }, "g")
  local P = lsdocs.Priority
  same({ P.FIRST, P.EARLY, P.NORMAL, P.LATE, P.LAST }, { 100, 300, 500, 700, 900 }, "Priority")
end

function tests.documents_are_write_only_and_after_is_gone()
  local plugin = lsdocs.plugin("p")
  raises(function()
    plugin:hook({
      id = "d",
      scope = Scope.DOCUMENT,
      stage = Stage.DRAFT,
      reads = { lsdocs.DOCUMENTS },
      writes = {},
    }, function() end)
  end, "documents is write-only")
  raises(function()
    plugin:hook({
      id = "d",
      scope = Scope.DOCUMENT,
      stage = Stage.DRAFT,
      reads = {},
      writes = {},
      after = { "x/y" },
    }, function() end)
  end, "`after` was removed")
end

function tests.node_kinds_come_from_the_sdk()
  same(Node.SECTION, { node = "section" }, "section")
  same(Node.LIST_ITEM, { node = "list_item" }, "list_item")
  same(Node.OBJECT_TARGET, { node = "object_target" }, "object_target")
end

function tests.bad_names_are_errors()
  raises(function()
    lsdocs.metadata("")
  end, "not a valid metadata key")
  raises(function()
    lsdocs.Collection("a b")
  end, "not a valid collection name")
  raises(function()
    lsdocs.custom("")
  end, "not a valid node kind")
  raises(function()
    lsdocs.role("py*")
  end, "not a valid role name")
  local plugin = lsdocs.plugin("p")
  raises(function()
    plugin:hook({
      id = "x",
      scope = Scope.DOCUMENT,
      stage = Stage.LAYOUT,
      reads = { "heading" },
      writes = {},
    }, function() end)
  end, "reads is a list")
  raises(function()
    plugin:hook(
      { id = "x", scope = "galaxy", stage = Stage.LAYOUT, reads = {}, writes = {} },
      function() end
    )
  end, "invalid declaration")
end

function tests.an_inspect_hook_returns_metadata_and_entries()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "toc",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = {},
    writes = {
      lsdocs.metadata("toc"),
      lsdocs.metadata("old"),
      lsdocs.Collection("headings", "integer"),
    },
  }, function(params)
    same(params.hook, "toc", "hook")
    local n = #params.document.children
    return {
      metadata = { toc = { n }, old = lsdocs.null },
      entries = { headings = { n } },
      dependencies = { "x.txt" },
    }
  end)
  -- No node kind written, so it is an inspect hook.
  local result = lsdocs.call(plugin, "hook/document", { hook = "toc", document = doc("a", "b") })
  same(result.metadata, { toc = { 2 } }, "metadata (null reads back as nil)")
  same(result.entries, { headings = { 2 } }, "entries")
  same(result.dependencies, { "x.txt" }, "dependencies")
  same(result.document, nil, "document")
end

function tests.an_inspect_hook_cannot_return_a_document()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "toc",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = {},
    writes = { lsdocs.metadata("toc") },
  }, function(params)
    return params.document
  end)
  raises(function()
    lsdocs.call(plugin, "hook/document", { hook = "toc", document = doc("a") })
  end, "cannot return a document")
end

function tests.undeclared_writes_are_errors()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "toc",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = {},
    writes = { lsdocs.metadata("toc") },
  }, function()
    return { metadata = { other = 1 } }
  end)
  raises(function()
    lsdocs.call(plugin, "hook/document", { hook = "toc", document = doc("a") })
  end, "other")
  plugin:hook(
    { id = "more", scope = Scope.DOCUMENT, stage = Stage.LAYOUT, reads = {}, writes = {} },
    function()
      return { entries = { undeclared = { 1 } } }
    end
  )
  raises(function()
    lsdocs.call(plugin, "hook/document", { hook = "more", document = doc("a") })
  end, "undeclared")
end

function tests.a_rewrite_hook_returns_the_document()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "shout",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = { Node.TEXT },
    writes = { Node.TEXT },
  }, function(params)
    for _, node in ipairs(params.document.children) do
      node.value = node.value:upper()
    end
    return params.document
  end)
  -- Writing every node kind makes it a rewrite hook too.
  plugin:hook({
    id = "any",
    scope = Scope.DOCUMENT,
    stage = Stage.LAYOUT,
    reads = {},
    writes = { lsdocs.ALL_NODES },
  }, function(params)
    return { document = params.document }
  end)
  local result = lsdocs.call(plugin, "hook/document", { hook = "shout", document = doc("a") })
  same(result.document.children, { text("A") }, "shout")
  result = lsdocs.call(plugin, "hook/document", { hook = "any", document = doc("a") })
  same(result.document.children, { text("a") }, "any")
end

function tests.a_project_hook_reads_entries_through_the_context()
  local plugin = lsdocs.plugin("p")
  local headings = lsdocs.Collection("headings", "integer")
  plugin:hook({
    id = "tree",
    scope = Scope.PROJECT,
    stage = Stage.EDIT,
    reads = { headings },
    writes = { lsdocs.Collection("tree", { list = "string" }) },
  }, function(params, ctx)
    same(params, { hook = "tree" }, "params")
    local sources = {}
    for i, entry in ipairs(ctx:entries(headings)) do
      sources[i] = entry.source
    end
    table.sort(sources)
    return { entries = { tree = { sources } } }
  end)
  local result = lsdocs.call(plugin, "hook/project", { hook = "tree" }, {
    collections = {
      headings = { { source = "b.txt", value = 1 }, { source = "a.txt", value = 2 } },
    },
  })
  same(result.entries, { tree = { { "a.txt", "b.txt" } } }, "entries")
end

function tests.reading_an_undeclared_or_undelivered_collection_fails()
  local plugin = lsdocs.plugin("p")
  plugin:hook({
    id = "tree",
    scope = Scope.PROJECT,
    stage = Stage.EDIT,
    reads = {},
    writes = {},
  }, function(_, ctx)
    ctx:entries("headings")
  end)
  raises(function()
    lsdocs.call(plugin, "hook/project", { hook = "tree" }, { collections = { headings = {} } })
  end, "headings")
  plugin:hook({
    id = "late",
    scope = Scope.PROJECT,
    stage = Stage.EDIT,
    reads = { lsdocs.Collection("later") },
    writes = {},
  }, function(_, ctx)
    ctx:entries("later")
  end)
  raises(function()
    lsdocs.call(plugin, "hook/project", { hook = "late" })
  end, "has not been delivered")
end

function tests.defines_are_declared_per_session()
  local plugin = lsdocs.plugin("p")
  plugin:defines({ nodes = { "custom:note", { name = "custom:x", override = true } } })
  local result = lsdocs.call(plugin, "initialize", { protocol_version = lsdocs.PROTOCOL_VERSION })
  same(result.capabilities.defines, {
    nodes = { { name = "custom:note" }, { name = "custom:x", override = true } },
  }, "defines")
end

function tests.commands_are_declared()
  local plugin = lsdocs.plugin("p")
  plugin:command("lint", "Check the files", function()
    return 0
  end)
  plugin:command("fonts", "List the fonts", function() end, { each = true })
  same(plugin:capabilities().commands, {
    { name = "lint", summary = "Check the files" },
    { name = "fonts", summary = "List the fonts", each = true },
  }, "commands")
  raises(function()
    plugin:command("Bad", "x", function() end)
  end, "is not valid")
end

-- ---- the port of transform-toc ----

-- Runs the hook of examples/transform_toc.lua on the cases in
-- tests/toc/items.json (at the repository root; tests/specs.rs reads it),
-- whose `toc` metadata, and document with `inline = true` (`inlined`), are
-- what the Rust plugin makes of them. The specs run with the working
-- directory at the crate.
local PDF = { name = "pdf", markup = "typst" }

function tests.collections_are_kept_by_format()
  local plugin = lsdocs.plugin("x")
  local nav = lsdocs.Collection("nav", "string")
  plugin:hook({
    id = "read",
    scope = Scope.PROJECT,
    stage = Stage.INDEX,
    reads = { nav, lsdocs.FORMAT },
    writes = {},
    formats = { "pdf" },
  }, function(_, ctx)
    local message = ctx.format.name .. " " .. ctx:entries(nav)[1].value
    return { diagnostics = { { severity = "info", message = message } } }
  end)
  same(plugin:capabilities().hooks[1].formats, { "pdf" }, "formats")
  for name, format in pairs({ pdf = PDF, html = "html" }) do
    local result = lsdocs.call(
      plugin,
      "hook/project",
      { hook = "read", format = format },
      { collections = { nav = { { value = name } } } }
    )
    same(result.diagnostics[1].message, name .. " " .. name, "entries")
  end
end

function tests.the_format_needs_a_declaration()
  local plugin = lsdocs.plugin("x")
  plugin:hook(
    { id = "ask", scope = Scope.PROJECT, stage = Stage.INDEX, reads = {}, writes = {} },
    function(_, ctx)
      return { diagnostics = { { severity = "info", message = ctx.format.name } } }
    end
  )
  raises(function()
    lsdocs.call(plugin, "hook/project", { hook = "ask" })
  end, "FORMAT")
end

function tests.plugins_draw_their_nodes()
  local plugin = lsdocs.plugin("x")
  plugin:defines({ nodes = { "custom:button" } })
  plugin:draw("button", { "html", "typst" }, function(params, ctx)
    same(ctx.format, params.format, "format")
    if params.format.markup == "typst" then
      return nil
    end
    return {
      nodes = { "<b>", params.node.children[1], "</b>" },
      files = { { path = "b.svg", content = { bytes = lsdocs.bytes("x") } } },
    }
  end)
  local link = { type = "link", url = "a.md", children = { { type = "text", value = "Go" } } }
  local nodes = { { type = "custom", kind = "button", children = { link } } }
  local request = { nodes = nodes, format = "html", source = "a.md" }
  local result = lsdocs.call(plugin, "draw", request)
  same(result.drawn[1], {
    { type = "raw", format = "html", value = "<b>" },
    link,
    { type = "raw", format = "html", value = "</b>" },
  }, "drawn")
  same(result.files[1].path, "b.svg", "files")
  request.format = PDF
  same(#lsdocs.call(plugin, "draw", request).drawn, 0, "not drawn")
end

function tests.renderers_give_their_formats()
  local plugin = lsdocs.plugin("x")
  local book = { name = "pdf", markup = "typst", separate = true, pages = false }
  plugin:render({ "txt", book }, function(params, ctx)
    same(ctx.format, params.format, "format")
    return ctx.format.markup .. " " .. #ctx.drawn_files
  end, { draws = { "custom:x" } })
  same(plugin:capabilities().render.formats[2].pages, false, "pages")
  local result = lsdocs.call(plugin, "render", { document = doc(), format = PDF })
  same(result.output, "typst 0", "output")
  raises(function()
    plugin:render({ { markup = "x" } }, function() end)
  end, "format")
end

function tests.the_toc_port_lists_items_as_the_rust_plugin()
  local plugin = dofile("examples/transform_toc.lua")
  for _, case in ipairs(require("toc_items")) do
    for _, inline in ipairs({ false, true }) do
      local settings = ("depth = %d\ninline = %s\n"):format(case.depth, tostring(inline))
      local result = lsdocs.call(
        plugin,
        "hook/document",
        { hook = "toc", document = { source = "a.md", children = case.children } },
        {
          settings = { ["lsdocs/toc/settings.toml"] = settings },
          config = { dir = ".", name = "toc" },
        }
      )
      local document = result.document
      same((document.metadata or {}).toc, case.toc, case.name)
      if inline and case.inlined then
        same(document.children, case.inlined, case.name .. ", inline")
      end
    end
  end
  same(plugin:capabilities().hooks[1].reads, {
    Node.SECTION,
    Node.HEADING,
    Node.OBJECT_TARGET,
    Node.ANCHOR,
  }, "reads")
end

return tests

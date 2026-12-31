-- A Lua port of the first-party `transform-toc` plugin (and of the Python
-- package's examples/transform_toc.py).
--
-- Collects each document's section tree and writes it to the document's
-- `toc` metadata: `{ { id, title, level, children } }`. A first section
-- with a level 1 heading is the page title and is left out. A custom node
-- with a `toc` attribute (`{ title, name, kind }`, the last two optional)
-- and an anchor as its first child is listed too, wherever it is, as
-- `{ id, title, name, kind, children }`: no `level`, and `name` and `kind`
-- only if given. With the setting `inline = true` it also inserts a nested
-- list of links to the sections (never to marked nodes) into the
-- document's first section, right after its title. Documents with nothing
-- to list are left alone. The setting `depth` (default 3) is the deepest
-- heading level listed; the marked nodes in a section too deep are listed
-- in its place.
--
-- Its output must match the Rust plugin exactly; see tests/toc_port.rs and
-- spec/plugin_spec.lua.
local lsdocs = require("lsdocs_plugin")

-- Its settings are lsdocs' own plugin's: `.config/lsdocs/<name>/settings.toml`.
local SETTINGS = "lsdocs/{name}/settings.toml"
local plugin = lsdocs.plugin("transform-toc-lua", "0.1.0", { config_files = { SETTINGS } })

-- The `key = value` lines of a settings file (integers, booleans, quoted
-- strings), which is all this plugin's settings use; Lua has no TOML
-- parser built in.
local function parse_settings(text)
  local out = {}
  for line in (text or ""):gmatch("[^\r\n]+") do
    local key, value = line:match("^%s*([%w_]+)%s*=%s*(.-)%s*$")
    if key and not line:match("^%s*#") then
      value = value:gsub("%s+#.*$", "")
      if value == "true" or value == "false" then
        out[key] = value == "true"
      elseif value:match('^".*"$') then
        out[key] = value:sub(2, -2)
      else
        out[key] = tonumber(value)
      end
    end
  end
  return out
end

local function settings(ctx)
  local path = SETTINGS:gsub("{name}", ctx.config.name)
  return parse_settings(ctx.settings[path])
end

local function plain_text(nodes)
  local out = {}
  for _, node in ipairs(nodes) do
    if node.type == "text" or node.type == "inline_code" then
      out[#out + 1] = node.value
    elseif node.type == "image" then
      out[#out + 1] = node.alt or ""
    elseif node.type ~= "code_block" then
      out[#out + 1] = plain_text(node.children or {})
    end
  end
  return table.concat(out)
end

local function append(list, items)
  for _, item in ipairs(items) do
    list[#list + 1] = item
  end
end

-- The entry, without its children, of a custom node whose `toc` attribute
-- asks for one, or nil: it needs a title, and an anchor as its first child.
-- The attribute is another plugin's, so it may be anything.
local function marked_entry(node)
  local toc = (node.attrs or {}).toc
  local anchor = (node.children or {})[1]
  if type(toc) ~= "table" or type(toc.title) ~= "string" or anchor == nil then
    return nil
  end
  if anchor.type ~= "object_target" and anchor.type ~= "anchor" then
    return nil
  end
  return {
    id = anchor.id,
    title = toc.title,
    name = type(toc.name) == "string" and toc.name or nil,
    kind = type(toc.kind) == "string" and toc.kind or nil,
  }
end

-- The sections among `nodes` (from index `from`), and in custom nodes among
-- them, as `{ id, title, level, children }` entries, leaving out sections
-- whose title is deeper than `depth`, or that have no id or title. With
-- `marked`, also the custom nodes that ask for it, as `{ id, title, name,
-- kind, children }`; those in a section that is left out, or in any other
-- node, take its place.
local function entries(nodes, depth, marked, from)
  local out = {}
  for i = from or 1, #nodes do
    local node = nodes[i]
    local children = node.children or {}
    local heading = children[1]
    if node.type == "custom" then
      local inner = entries(children, depth, marked)
      local entry = marked and marked_entry(node)
      if entry then
        entry.children = inner
        out[#out + 1] = entry
      else
        append(out, inner)
      end
    elseif
      node.type == "section"
      and node.id ~= nil
      and heading ~= nil
      and heading.type == "heading"
      and heading.level <= depth
    then
      out[#out + 1] = {
        id = node.id,
        title = plain_text(heading.children or {}),
        level = heading.level,
        children = entries(children, depth, marked, 2),
      }
    elseif marked then
      -- Not listed itself, nor is any section in it: none is shallow enough.
      append(out, entries(children, 0, true))
    end
  end
  return out
end

-- A list of links to `items`, with each item's children nested inside it.
local function link_list(items)
  local out = {}
  for _, item in ipairs(items) do
    local children = {
      {
        type = "paragraph",
        children = {
          {
            type = "link",
            url = "#" .. item.id,
            children = { { type = "text", value = item.title } },
          },
        },
      },
    }
    if #item.children > 0 then
      children[#children + 1] = link_list(item.children)
    end
    out[#out + 1] = { type = "list_item", children = children }
  end
  return { type = "list", children = out }
end

-- `list` of entries with the children of the one at `at` in its place.
local function without(list, at)
  local out = {}
  for i, entry in ipairs(list) do
    append(out, i == at and entry.children or { entry })
  end
  return out
end

-- Reads the section tree and the anchors of marked nodes (a page of those
-- may have no heading); writes the `toc` metadata, and with `inline = true`
-- the `custom:toc` node inserted into the first section and the list
-- nodes inside it (declared either way: it only adds ordering).
plugin:hook({
  id = "toc",
  scope = lsdocs.Scope.DOCUMENT,
  stage = lsdocs.Stage.LAYOUT,
  reads = {
    lsdocs.Node.SECTION,
    lsdocs.Node.HEADING,
    lsdocs.Node.OBJECT_TARGET,
    lsdocs.Node.ANCHOR,
  },
  writes = {
    lsdocs.metadata("toc"),
    lsdocs.custom("toc"),
    lsdocs.Node.LIST,
    lsdocs.Node.LIST_ITEM,
    lsdocs.Node.PARAGRAPH,
    lsdocs.Node.LINK,
    lsdocs.Node.TEXT,
  },
}, function(params, ctx)
  local document = params.document
  local config = settings(ctx)
  local depth = config.depth or 3
  if depth < 0 then
    depth = 3
  end
  local toc = entries(document.children, depth, true)
  -- The page title (a level 1 first section) is not an entry.
  for i, entry in ipairs(toc) do
    if entry.level ~= nil then
      if entry.level == 1 then
        toc = without(toc, i)
      end
      break
    end
  end
  if #toc > 0 then
    document.metadata = document.metadata or {}
    document.metadata.toc = toc
  end
  -- The inline list holds sections only, without the first one, whatever
  -- its level is.
  local items = without(entries(document.children, depth, false), 1)
  local title
  for _, node in ipairs(document.children) do
    if node.type == "section" then
      title = node
      break
    end
  end
  if config.inline and #items > 0 and title ~= nil then
    local children = title.children or {}
    title.children = children
    local at = (children[1] and children[1].type == "heading") and 2 or 1
    table.insert(children, at, { type = "custom", kind = "toc", children = { link_list(items) } })
  end
  return document
end)

-- `lua` sets `arg` for the script it runs; a test loads this file for the
-- plugin.
if arg then
  plugin:serve()
end
return plugin

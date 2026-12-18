-- A plugin with two commands, for the command line's tests: `echo` prints
-- each argument on its own line; `exit-with` exits with the code given.
-- Run it with lsdocs-lua (or lua with the module installed).
local lsdocs = require("lsdocs_plugin")

local plugin = lsdocs.plugin("lua-commands", "0.1.0")

plugin:command("echo", "Print each argument on its own line", function(args)
  for _, a in ipairs(args) do
    print(a)
  end
  return 0
end)

plugin:command("exit-with", "Exit with the code given", function(args)
  return tonumber(args[1])
end)

os.exit(plugin:main())

'use strict'

// A plugin with two commands, for the command line's tests: `echo` prints
// each argument on its own line; `exit-with` exits with the code given.

const { definePlugin } = require('..')

const plugin = definePlugin({ name: 'js-commands', version: '0.1.0' })

plugin.command('echo', 'Print each argument on its own line', (args) => {
  for (const arg of args) console.log(arg)
  return 0
})

plugin.command('exit-with', 'Exit with the code given', (args) => Number(args[0]))

if (require.main === module) plugin.main()

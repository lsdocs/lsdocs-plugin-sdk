'use strict'

// Plugin commands: declared, run standalone by main(), and run by a host
// over a pipe with the handler's output on stdout.

const path = require('node:path')
const test = require('node:test')
const assert = require('node:assert/strict')
const { spawnSync } = require('node:child_process')
const { definePlugin, PROTOCOL_VERSION } = require('..')
const testing = require('../testing')

const EXAMPLE = path.join(__dirname, '..', 'examples', 'commands.js')

const run = (...args) => spawnSync(process.execPath, [EXAMPLE, ...args], { encoding: 'utf8', timeout: 60000 })

test('a command is declared', () => {
  const plugin = definePlugin({ name: 'p' })
  plugin.command('lint', 'Check the files', () => 0)
  plugin.command('fonts', 'List the fonts', () => 0, { each: true })
  assert.deepEqual(plugin.capabilities.commands, [
    { name: 'lint', summary: 'Check the files' },
    { name: 'fonts', summary: 'List the fonts', each: true },
  ])
  assert.throws(() => plugin.command('Bad', 'x', () => 0), TypeError)
})

test('a command runs standalone', () => {
  const out = run('echo', 'a', '--b')
  assert.equal(out.status, 0, out.stderr)
  assert.deepEqual(out.stdout.split(/\r?\n/).filter(Boolean), ['a', '--b'])
  assert.equal(run('exit-with', '7').status, 7)
})

test('a served command prints to stdout', async () => {
  const result = await testing.runCommand([process.execPath, EXAMPLE], 'echo', ['hi'])
  assert.equal(result.exitCode, 0, result.stderr.toString())
  assert.deepEqual(result.stdout.toString().split(/\r?\n/).filter(Boolean), ['hi'])
  assert.ok(!result.stderr.toString().includes('hi'))
})

test('--version names the protocol', () => {
  const out = run('--version')
  assert.equal(out.status, 0)
  assert.equal(out.stdout.trim(), `js-commands 0.1.0 (protocol ${PROTOCOL_VERSION})`)
  assert.equal(PROTOCOL_VERSION, '0.11.1')
})

test('an unknown command is a usage error', () => {
  const out = run('nope')
  assert.equal(out.status, 2)
  assert.match(out.stderr, /nope/)
})

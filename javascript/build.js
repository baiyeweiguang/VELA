'use strict'
const { execFileSync } = require('node:child_process')
const path = require('node:path')
const fs = require('node:fs')
const cwd = path.resolve(__dirname, '..')
const release = process.argv.includes('--release')
const options = { cwd, stdio: 'inherit' }
execFileSync(
  'cargo',
  ['build', '--locked', '-p', 'vela-node', ...(release ? ['--release'] : [])],
  options,
)
const dir = process.env.CARGO_TARGET_DIR || 'target'
const library = { darwin: 'libvela_node.dylib', linux: 'libvela_node.so', win32: 'vela_node.dll' }[
  process.platform
]
fs.copyFileSync(
  path.resolve(cwd, dir, release ? 'release' : 'debug', library),
  path.join(__dirname, 'vela.node'),
)

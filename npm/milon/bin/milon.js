#!/usr/bin/env node
// The package holds one binary per system. This file finds and runs the right one.
const { spawn } = require('node:child_process')
const { accessSync, constants, existsSync } = require('node:fs')
const { join } = require('node:path')

// Windows on ARM also runs programs for x64.
const windows = process.platform === 'win32'
const system = `${process.platform}-${process.arch}`
const target = system === 'win32-arm64' ? 'win32-x64' : system
const path = join(__dirname, '..', 'binaries', target, windows ? 'milon.exe' : 'milon')
if (!existsSync(path)) stop(`milon does not support ${target} yet`)

function stop(message) {
  console.error(`error: ${message}`)
  process.exit(2)
}

if (!windows && process.execve) {
  // When `execve` fails it ends Node.js with a long report, so this first checks what can fail.
  try {
    accessSync(path, constants.X_OK)
  } catch (error) {
    stop(`could not start milon: ${error.message}`)
  }
  // Becomes milon, so that a signal for this process always gets there.
  process.execve(path, [path, ...process.argv.slice(2)], process.env)
}
// Without `execve`, a signal for this process alone would be lost: milon cannot get it from here,
// because the terminal sends Ctrl-C to both, and a second one skips the teardown.
if (!windows && !process.versions.bun) stop(`milon needs Node.js 22.15, 23.11 or newer, and this is ${process.version}. Update Node.js`)

const child = spawn(path, process.argv.slice(2), { stdio: 'inherit' })
child.on('error', error => stop(`could not start milon: ${error.message}`))

// The terminal sends Ctrl-C to both processes, and milon decides what it means.
process.on('SIGINT', () => {})
for (const signal of ['SIGTERM', 'SIGHUP']) process.on(signal, () => child.kill(signal))

child.on('exit', (code, signal) => {
  if (!signal) process.exit(code)
  process.removeAllListeners(signal)
  process.kill(process.pid, signal)
})

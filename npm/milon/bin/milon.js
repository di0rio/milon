#!/usr/bin/env node
// The package holds one binary per system. This file finds and runs the right one.
const { spawn } = require('node:child_process')
const { accessSync, constants, existsSync } = require('node:fs')
const { join } = require('node:path')

// Windows on ARM also runs programs for x64.
const system = `${process.platform}-${process.arch}`
const target = system === 'win32-arm64' ? 'win32-x64' : system
const path = join(__dirname, '..', 'binaries', target, process.platform === 'win32' ? 'milon.exe' : 'milon')
if (!existsSync(path)) {
  console.error(`error: milon does not support ${target} yet`)
  process.exit(2)
}

// Becomes milon, so that a signal for this process always gets there. Node.js before 22.15 and
// Windows cannot do it. When it fails it ends Node.js, so this first checks what can fail.
if (process.execve && process.platform !== 'win32' && canRun()) {
  process.execve(path, [path, ...process.argv.slice(2)], process.env)
}

function canRun() {
  try {
    accessSync(path, constants.X_OK)
    return true
  } catch {
    return false
  }
}

const child = spawn(path, process.argv.slice(2), { stdio: 'inherit' })
child.on('error', error => {
  console.error(`error: could not start milon: ${error.message}`)
  process.exit(2)
})

// The terminal sends Ctrl-C to both processes, and milon decides what it means.
process.on('SIGINT', () => {})
for (const signal of ['SIGTERM', 'SIGHUP']) process.on(signal, () => child.kill(signal))

child.on('exit', (code, signal) => {
  if (!signal) process.exit(code)
  process.removeAllListeners(signal)
  process.kill(process.pid, signal)
})

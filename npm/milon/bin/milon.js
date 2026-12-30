#!/usr/bin/env node
// npm installs one more package, with the binary of this system. This file finds and runs it.
const { spawn } = require('node:child_process')
const { accessSync, constants } = require('node:fs')

const windows = process.platform === 'win32'
// Not `win32`: npm refused `milon-cli-win32-x64` as spam.
const system = `${windows ? 'windows' : process.platform}-${process.arch}`
// Windows on ARM also runs programs for x64.
const target = system === 'windows-arm64' ? 'windows-x64' : system
const name = `milon-cli-${target}`
if (!(name in require('../package.json').optionalDependencies)) stop(`milon does not support ${target} yet`)
let path
try {
  path = require.resolve(`${name}/${windows ? 'milon.exe' : 'milon'}`)
} catch {
  // https://github.com/npm/cli/issues/4828
  stop(`the package ${name} is not installed. A lockfile from another system can cause this, or an install without optional packages. Remove node_modules and the lockfile, and install again`)
}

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

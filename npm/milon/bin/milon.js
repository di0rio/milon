#!/usr/bin/env node
// npm installs only the binary package that fits this machine. This file finds and runs it.
const { spawn } = require('node:child_process')

const target = `${process.platform}-${process.arch}`
const binary = process.platform === 'win32' ? 'milon.exe' : 'milon'

let path
try {
  path = require.resolve(`milon-${target}/${binary}`)
} catch {
  console.error(
    `error: milon has no binary for ${target}. If this system is supported, reinstall without --no-optional or --omit=optional.`,
  )
  process.exit(2)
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

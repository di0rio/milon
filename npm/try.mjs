// Tries the finished packages the way a user does: `node npm/try.mjs <folder with the .tgz files>`.
// It makes its own project, so that no change of a fixture can stop a release.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const tarballs = resolve(process.argv[2])
const folder = mkdtempSync(join(tmpdir(), 'milon-try-'))
const windows = process.platform === 'win32'
const system = `milon-cli-${windows ? 'windows-x64' : `${process.platform}-${process.arch}`}`
// The registry does not have them yet, so npm gets the one for this system too.
const packages = readdirSync(tarballs).filter(name => /^milon-cli-\d/.test(name) || name.startsWith(system)).map(name => join(tarballs, name).replaceAll('\\', '/'))
assert.equal(packages.length, 2, `milon-cli and ${system} in ${tarballs}`)
// These failures are on purpose, and do not belong on the page of the job.
const { GITHUB_STEP_SUMMARY: _, ...env } = process.env
const write = (name, text) => writeFileSync(join(folder, name), text)

function run(command, ...args) {
  // On Windows, npm and npx are scripts, and those need a shell.
  const { status, stdout, stderr } = spawnSync(command, args, { cwd: folder, env, encoding: 'utf8', shell: windows })
  return { status, text: stdout + stderr }
}
function check(what, { status, text }, expected, ...parts) {
  assert.equal(status, expected, `${what}\n${text}`)
  for (const part of parts) assert.ok(text.includes(part), `${what}: no "${part}" in\n${text}`)
  console.log(`ok  ${what}`)
}

write('package.json', '{ "type": "module", "private": true }')
write('adds.test.ts', "import { expect, it } from 'vitest'\nit('adds', () => { const two: number = 1 + 1; expect(two).toBe(2) })\n")
write('double.ts', 'export const double = (value: number) => value * 2\n')
write('package.test.ts', "import color from 'picocolors'\nimport { expect, it } from 'vitest'\nimport { double } from './double'\nit('uses a package', () => expect(color.createColors(false).red(String(double(2)))).toBe('4'))\n")
write('dom.test.ts', "// @vitest-environment jsdom\nimport { expect, it } from 'vitest'\nit('has a page', () => { document.body.innerHTML = '<p>hi</p>'; expect(document.querySelector('p')?.textContent).toBe('hi') })\n")
check('install', run('npm', 'install', '--no-fund', '--no-audit', 'vitest', '@vitest/coverage-v8', 'jsdom', 'picocolors', ...packages), 0)

const milon = (...args) => run('npx', 'milon', ...args)
check('version', milon('--version'), 0, 'milon ')
const passes = milon('run', '--junit', 'report.xml')
check('passing tests, a package and jsdom', passes, 0, 'Files  3 passed', 'Tests  3 passed')
assert.ok(!passes.text.includes('own engine'), passes.text)
assert.match(readFileSync(join(folder, 'report.xml'), 'utf8'), /tests="3" failures="0"/)
check('coverage', milon('run', '--coverage'), 0, 'double.ts', '100')

write('fails.test.ts', "import { expect, it } from 'vitest'\nit('fails', () => expect(1).toBe(2))\n")
check('a failing test', milon('run'), 1, 'Tests  1 failed, 3 passed', 'fails.test.ts:2:')

// Windows has no way to send Ctrl-C to another process alone.
if (!windows) {
  write('stuck.test.ts', "import { it } from 'vitest'\nit('never ends', () => { console.log(`stuck ${process.pid}`); return new Promise(() => {}) }, 0)\n")
  // The terminal sends it to the whole group, so also to npx and to the script of the package.
  await interrupt('Ctrl-C', 'npx', ['milon'], child => -child.pid)
  // Docker and other programs send it only to the process that they started.
  await interrupt('SIGINT for one process', process.execPath, ['node_modules/milon-cli/bin/milon.js'], child => child.pid)
}
// npm can leave the package of this system out, and then milon has to say what to do.
rmSync(join(folder, 'node_modules', system), { recursive: true, force: true, maxRetries: 5 })
check('without the binary', milon('--version'), 2, `the package ${system} is not installed`)
rmSync(folder, { recursive: true, force: true, maxRetries: 5 })

async function interrupt(what, command, args, target) {
  const child = spawn(command, [...args, 'run', 'stuck'], { cwd: folder, env, detached: true, stdio: ['ignore', 'pipe', 'inherit'] })
  const worker = await new Promise(done => {
    let text = ''
    child.stdout.on('data', data => {
      const found = /stuck (\d+)/.exec((text += data))
      if (found) done(Number(found[1]))
    })
  })
  const late = setTimeout(() => process.kill(-child.pid, 'SIGKILL'), 20_000)
  const ended = new Promise(done => child.once('exit', (code, signal) => done(signal ?? code)))
  process.kill(target(child), 'SIGINT')
  const how = await ended
  clearTimeout(late)
  // npx ends with the signal itself, and otherwise passes on the exit code of milon.
  assert.ok(how === 130 || how === 'SIGINT', `${what} ended with ${how}`)
  await new Promise(done => setTimeout(done, 2000))
  assert.throws(() => process.kill(worker, 0), 'the worker is still there')
  console.log(`ok  ${what}`)
}

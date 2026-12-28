// Runs the tests of real projects in both engines and shows every test that does not end in the
// same way. Its downloads and results stay in `target/compare`.
//
//   node compare/compare.mjs                 every project
//   node compare/compare.mjs ufo hono        some of them
//   node compare/compare.mjs --time ufo      measures how long the runs take instead
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

const here = import.meta.dirname
const work = resolve(here, '../target/compare')
const milon = resolve(process.env.MILON ?? join(here, '../target/release/milon'))
const windows = process.platform === 'win32'

const wanted = process.argv.slice(2).filter(it => !it.startsWith('--'))
const times = process.argv.includes('--time')
const projects = JSON.parse(readFileSync(join(here, 'projects.json'), 'utf8')).filter(({ name }) => wanted.length === 0 || wanted.includes(name))

/** Waits for a command. `ok` lists the exit codes that are no reason to stop. */
function run(command, args, { cwd, env = {}, ok = [0] } = {}) {
  return new Promise((done, fail) => {
    // Only `.cmd` files need a shell, and their arguments here have no spaces.
    const child = spawn(command, args, { cwd, env: { ...process.env, ...env }, shell: windows && command === 'npx', stdio: ['ignore', 'pipe', 'pipe'] })
    let stdout = ''
    let stderr = ''
    child.stdout.setEncoding('utf8').on('data', text => (stdout += text))
    child.stderr.setEncoding('utf8').on('data', text => (stderr += text))
    child.on('error', fail)
    child.on('close', code => (ok.includes(code) ? done({ code, stdout, stderr }) : fail(new Error(`${command} ${args.join(' ')} ended with ${code}\n${(stderr + stdout).slice(-2000)}`))))
  })
}

async function download({ name, repo, commit, prepare }) {
  const folder = join(work, name)
  const done = join(work, `${name}.commit`)
  if (existsSync(done) && readFileSync(done, 'utf8') === commit) return folder
  rmSync(folder, { recursive: true, force: true })
  mkdirSync(folder, { recursive: true })
  const git = (...args) => run('git', args, { cwd: folder })
  await git('init', '--quiet')
  await git('fetch', '--quiet', '--depth=1', `https://github.com/${repo}`, commit)
  await git('checkout', '--quiet', 'FETCH_HEAD')
  // The project says which pnpm wrote its lockfile. No script of a package has to run.
  const { packageManager, devEngines } = JSON.parse(readFileSync(join(folder, 'package.json'), 'utf8'))
  const pnpm = packageManager?.split('+')[0] ?? `pnpm@${devEngines?.packageManager?.version ?? 'latest'}`
  const lock = existsSync(join(folder, 'pnpm-lock.yaml')) ? '--frozen-lockfile' : '--no-lockfile'
  const install = existsSync(join(folder, 'package-lock.json')) ? ['npm', '--prefix', folder, 'ci', '--legacy-peer-deps'] : [pnpm, '-C', folder, 'install', lock]
  // From here, because npm refuses to start in a project that asks for another manager.
  const npx = (...args) => run('npx', ['--yes', ...args], { cwd: work, env: { CI: 'true' } })
  await npx(...install, '--ignore-scripts')
  if (prepare) await npx(pnpm, '-C', folder, 'run', '-r', prepare)
  writeFileSync(done, commit)
  return folder
}

/** Every test with how it ended, and what milon said about the engine. */
async function results(folder, engine, { name, options = [], skipOnWindows = [] }) {
  const skip = windows ? skipOnWindows.map(file => `--exclude=${file}`) : []
  const args = ['run', `--root=${folder}`, `--engine=${engine}`, '--json', ...options, ...skip]
  const { stdout, stderr } = await run(milon, args, { cwd: folder, ok: [0, 1], env: { XDG_CACHE_HOME: join(work, 'cache', name) } })
  const found = new Map()
  const add = (key, status) => found.set(key, [...(found.get(key) ?? []), status].sort())
  const warnings = []
  for (const line of stdout.split('\n')) {
    if (!line.startsWith('{')) continue
    const event = JSON.parse(line)
    const file = event.file && [event.file.project, event.file.path].filter(Boolean).join(':')
    if (event.type === 'test_finished') add(`${file} > ${event.test.path.join(' > ')}`, event.test.status)
    if (event.type === 'file_finished') add(file, event.status)
    if (event.type === 'run_finished') add('the run', `${event.outcome}, ${event.errors.length} errors`)
    if (event.type === 'warning') warnings.push(event.message)
  }
  if (!found.has('the run')) throw new Error(`${name} has no result with ${engine}\n${stderr.slice(-2000)}`)
  return { found, warnings }
}

function differences(vitest, native) {
  const keys = [...new Set([...vitest.keys(), ...native.keys()])]
  return keys.filter(key => String(vitest.get(key)) !== String(native.get(key))).map(key => ({ key, vitest: String(vitest.get(key) ?? 'missing'), milon: String(native.get(key) ?? 'missing') }))
}

async function compare(project, folder) {
  // One after the other, because some tests listen on a fixed port.
  const both = async () => [await results(folder, 'vitest', project), await results(folder, 'native', project)]
  const [vitest, native] = await both()
  let different = differences(vitest.found, native.found)
  if (different.length > 0) {
    // An unstable test differs from itself too.
    const [again, nativeAgain] = await both()
    const stable = key => String(vitest.found.get(key)) === String(again.found.get(key)) && String(native.found.get(key)) === String(nativeAgain.found.get(key))
    different = different.filter(({ key }) => stable(key))
  }
  const tests = [...vitest.found].filter(([key]) => key.includes(' > ')).flatMap(([, statuses]) => statuses)
  const count = status => tests.filter(it => it === status).length
  return { name: project.name, passed: count('passed'), skipped: count('skipped'), failed: count('failed'), different, warnings: native.warnings }
}

/** The middle of some runs, in seconds. */
async function measure(project, folder, engine, keepsCache) {
  const cache = join(work, 'cache', `${project.name}-time`)
  const env = { XDG_CACHE_HOME: cache }
  const args = ['run', `--root=${folder}`, `--engine=${engine}`, ...(project.options ?? [])]
  const taken = []
  if (keepsCache) await run(milon, args, { cwd: folder, ok: [0, 1], env })
  for (let i = 0; i < 5; i++) {
    if (!keepsCache) rmSync(cache, { recursive: true, force: true })
    const start = performance.now()
    await run(milon, args, { cwd: folder, ok: [0, 1], env })
    taken.push((performance.now() - start) / 1000)
  }
  return taken.sort((a, b) => a - b)[2]
}

mkdirSync(work, { recursive: true })
const folders = await Promise.allSettled(projects.map(download))
let failed = false
const rows = []
for (const [index, project] of projects.entries()) {
  const { value: folder, reason } = folders[index]
  try {
    if (reason) throw reason
    if (times) {
      const vitest = await measure(project, folder, 'vitest', false)
      const first = await measure(project, folder, 'native', false)
      const next = await measure(project, folder, 'native', true)
      rows.push([project.name, ...[vitest, first, next].map(it => `${it.toFixed(2)} s`)])
    } else {
      const { name, passed, skipped, failed: broken, different, warnings } = await compare(project, folder)
      rows.push([name, passed, skipped, broken, different.length])
      for (const warning of warnings) console.log(`${name}: ${warning}`)
      for (const { key, vitest, milon } of different.slice(0, 20)) console.log(`${name}: ${key}\n  Vitest: ${vitest}\n  milon:  ${milon}`)
      failed ||= different.length > 0
    }
  } catch (error) {
    failed = true
    console.log(`${project.name}: ${error.message}`)
  }
}
const head = times ? ['Project', 'Vitest', 'milon, first run', 'milon, later runs'] : ['Project', 'Passed', 'Skipped', 'Failed in Vitest', 'Different']
console.log(['', ...[head, head.map(() => '---'), ...rows].map(row => `| ${row.join(' | ')} |`)].join('\n'))
process.exitCode = failed ? 1 : 0

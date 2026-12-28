// Runs `globalSetup` in a process of its own. It stays until milon closes its input, and then
// runs the teardown.
import { inspect } from 'node:util'
import { serialize } from 'node:v8'
import { clean, inCi, list, open } from './config.mjs'

process.execArgv = []

const { root, watch, projects: wanted, options } = JSON.parse(process.argv[2])
// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)
// Exit from the callback: on Windows, pipes are asynchronous and would lose the last lines.
const exit = code => process.stdout.write('', () => process.exit(code))
// Listening before the setup runs, because milon can ask for the end during it.
const asked = new Promise(done => process.stdin.on('end', done).on('error', done).resume())

/** Stops everything, because only Vitest has what the setup asks for. */
class Unfit extends Error {}
/** An object whose missing parts end the run here, instead of being `undefined`. */
const only = (name, parts) =>
  new Proxy(parts, {
    get(_, key) {
      // `await` and the console look for these.
      if (key in parts || typeof key === 'symbol' || key === 'then' || key === 'toJSON') return parts[key]
      unfit ??= new Unfit(`a globalSetup that uses ${name}.${key}`)
      throw unfit
    },
    ownKeys() {
      throw (unfit ??= new Unfit(`a globalSetup that copies ${name}`))
    },
  })
let unfit

/** What a setup file can use of the project. */
function projectFor(project, main, vitest) {
  project.provided = { ...project.config.provide }
  const provide = (key, value) => {
    try {
      structuredClone(value)
    } catch (cause) {
      throw new Error(`Cannot provide "${key}" because it's not serializable.`, { cause })
    }
    project.provided[key] = value
  }
  const onTestsRerun = () => {
    // Only Vitest can call these when a file changes.
    if (watch) throw (unfit ??= new Unfit('a globalSetup that uses onTestsRerun'))
  }
  return only('project', {
    name: project.name,
    config: project.shown,
    globalConfig: main.shown,
    vite: project.server,
    vitest,
    provide,
    onTestsRerun,
    getProvidedContext: () => ({ ...main.provided, ...project.provided }),
    isRootProject: () => project === main,
  })
}

const teardowns = []
async function setUp(project, handle, { createServerModuleRunner }) {
  const files = list(project.config.globalSetup)
  if (files.length === 0) return
  const runner = createServerModuleRunner(project.server.environments.ssr, { hmr: false })
  const parts = await Promise.all(
    files.map(async file => {
      const module = await runner.import(file)
      for (const name of ['default', 'setup', 'teardown']) {
        if (module[name] != null && typeof module[name] !== 'function') throw new Error(`invalid export in globalSetup file ${file}: ${name} must be a function`)
      }
      if (module.default) return { file, setup: module.default }
      if (module.setup || module.teardown) return { file, setup: module.setup, teardown: module.teardown }
      throw new Error(`invalid globalSetup file ${file}. Must export setup, teardown or have a default export`)
    }),
  )
  const own = []
  teardowns.push(own)
  for (const { file, setup, teardown } of parts) {
    if (teardown) own.push(teardown)
    const returned = await setup?.(handle)
    if (returned == null || teardown) continue
    if (typeof returned !== 'function') throw new TypeError(`invalid return value in globalSetup file ${file}. Must return a function`)
    own.push(returned)
  }
}

/** Returns whether everything ended well. */
async function tearDown() {
  let failed = false
  for (const own of teardowns.reverse()) {
    try {
      for (const teardown of own.reverse()) await teardown()
    } catch (error) {
      failed = true
      console.error('error during close', error)
    }
  }
  await opened?.close().catch(() => {})
  return !failed
}

let opened
try {
  opened = await open({ root, options, serve: true, forNode: true })
  const before = { ...process.env }
  const { root: main, projects } = opened
  const everyone = [...new Set([...projects, main])]
  for (const project of everyone) {
    // Before Vitest 5, only the root knew whether it watches. Projects had the default.
    const watches = opened.major < 5 && project !== main ? (inCi ? false : undefined) : Boolean(watch)
    project.parts = { ...project.config, mode: project.vite.mode, watch: watches }
    project.shown = only('project.config', project.parts)
  }
  const looks = () => inspect(everyone.map(project => project.parts), { depth: 9, maxArrayLength: null, maxStringLength: null })
  const asWritten = looks()
  const shown = []
  const vitest = only('vitest', { version: opened.version, config: main.shown, vite: main.server, projects: shown })
  const all = new Set([...projects.filter(project => !wanted || wanted.includes(project.name)), main])
  const handles = new Map(everyone.map(project => [project, projectFor(project, main, vitest)]))
  shown.push(...projects.map(project => handles.get(project)))
  for (const project of all) await setUp(project, handles.get(project), opened.module)
  // The workers already have it.
  if (looks() !== asWritten) unfit ??= new Unfit('a globalSetup that changes the config')
  if (unfit) throw unfit
  const env = {}
  for (const key of Object.keys({ ...before, ...process.env })) {
    if (before[key] !== process.env[key]) env[key] = process.env[key] ?? null
  }
  const provided = Object.fromEntries(projects.map(project => [project.name, serialize({ ...main.provided, ...project.provided }).toString('base64')]))
  send({ type: 'setup', env, provided })
  // Without `await`: when a teardown never settles and nothing else runs, Node ends with 13
  // for the module that waits. For Vitest it is fine.
  asked.then(tearDown).then(ended => exit(process.exitCode || (ended ? 0 : 1)))
} catch (error) {
  await tearDown()
  if (unfit) {
    send({ type: 'setup_unfit', what: unfit.message })
    exit(0)
  } else {
    send({ type: 'setup_failed', name: clean(error?.name ?? 'Error'), message: clean(error?.message ?? error) })
    exit(1)
  }
}

// Runs test files inside Node, one after another. Rust finds, compiles and schedules them.
//
// Vitest's own worker code runs the tests, so `vi`, `expect`, hooks and snapshots are the
// real ones. This file answers what that code would ask Vitest's server, loads packages,
// and gives every test file a clean process without starting a new one.
import { existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { createRequire, isBuiltin, Module, syncBuiltinESMExports } from 'node:module'
import { dirname, relative, sep } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { promisify, stripVTControlCharacters } from 'node:util'
import { deserialize } from 'node:v8'
import vm from 'node:vm'

process.execArgv = []
const { setTimeout, setInterval, setImmediate, clearTimeout, clearImmediate } = globalThis
const exitProcess = process.exit.bind(process)
const writeStdout = process.stdout.write.bind(process.stdout)
const startFolder = process.cwd()

// The leading newline ends any partial line that other code left on stdout.
const send = message => writeStdout(`\n\x1e${JSON.stringify(message)}\n`)
const emit = event => send({ type: 'event', event })
const clean = value => stripVTControlCharacters(String(value ?? ''))

let setup
let root
let vitestRoot
let vitestIndex
/** The project's compiled files, by id. */
const sources = new Map()

// ---- Packages ----------------------------------------------------------------------------

let packages = {}
const natives = new Map()
/** Filled again for each test file, so no package keeps state from another file. */
let loaded = new Map()

const nodeRequires = new Map()
function nodeRequire(id) {
  if (!nodeRequires.has(id)) nodeRequires.set(id, createRequire(id))
  return nodeRequires.get(id)
}

const isVitest = specifier => /^@?vitest(\/|$)/.test(specifier)

function requireNative(id, specifier = id) {
  // The test runtime was loaded with `import`, and must stay the only copy.
  if (natives.has(specifier)) return natives.get(specifier)
  return nodeRequire(id)(specifier)
}

const lazy = (object, key, get) => Object.defineProperty(object, key, { enumerable: true, configurable: true, get })

/** What `import` gives for a CommonJS value. */
function toNamespace(value) {
  const namespace = Object.create(null, { [Symbol.toStringTag]: { value: 'Module' } })
  if (value !== null && (typeof value === 'object' || typeof value === 'function') && !Array.isArray(value)) {
    for (const key of Object.keys(value)) if (key !== 'default') lazy(namespace, key, () => value[key])
  }
  lazy(namespace, 'default', () => value)
  return namespace
}

const builtins = new Map()
function builtinNamespace(name) {
  if (!builtins.has(name)) {
    const value = nodeRequire(`${startFolder}/x.js`)(name)
    // Reads through, because tests replace functions of built-in modules.
    builtins.set(name, new Proxy(value, { get: (target, key) => (key === 'default' ? target : target[key]), has: (target, key) => key === 'default' || key in target }))
  }
  return builtins.get(name)
}

function importMeta(id) {
  return {
    url: pathToFileURL(id).href,
    filename: id,
    dirname: dirname(id),
    main: false,
    resolve: specifier => (isBuiltin(specifier) ? specifier : pathToFileURL(packages[id][1][specifier] ?? nodeRequire(id).resolve(specifier)).href),
  }
}

/** Runs a package file once per test file and returns its record. */
function load(id) {
  let record = loaded.get(id)
  if (record) {
    if (record.failed) throw record.error
    return record
  }
  const [kind, imports, requires, run] = packages[id]
  record = { kind, namespace: null, module: null }
  loaded.set(id, record)
  try {
    if (kind === 'native') {
      const value = requireNative(id)
      record.module = { exports: value }
      if (natives.has(id) || value?.[Symbol.toStringTag] === 'Module') record.namespace = value
    } else if (kind === 'cjs') {
      runCommonJs(id, record, run, requires)
    } else {
      const namespace = (record.namespace = Object.create(null, { [Symbol.toStringTag]: { value: 'Module' } }))
      const define = (name, get) => lazy(namespace, name, get)
      const exportAll = from => {
        for (const key of Object.keys(from)) if (key !== 'default' && !(key in namespace)) lazy(namespace, key, () => from[key])
      }
      run(namespace, importMeta(id), specifier => importNow(id, specifier, imports), importer(id, imports), exportAll, define)
    }
  } catch (error) {
    Object.assign(record, { failed: true, error })
    throw error
  }
  return record
}

function runCommonJs(id, record, run, requires) {
  const module = Object.create(Module.prototype)
  Object.assign(module, { id, filename: id, path: dirname(id), exports: {}, loaded: false, children: [] })
  lazy(module, 'paths', () => Module._nodeModulePaths(dirname(id)))
  record.module = module
  const require = specifier => {
    const to = requires[specifier]
    if (to) return exportsOf(load(to))
    if (isBuiltin(specifier) || natives.has(specifier)) return requireNative(id, specifier)
    // The path was built at run time, so Rust could not know it.
    const file = nodeRequire(id).resolve(specifier)
    if (packages[file]) return exportsOf(load(file))
    if (!/\.c?js$/.test(file)) return nodeRequire(id)(specifier)
    if (loaded.has(file)) return loaded.get(file).module.exports
    const extra = { kind: 'cjs' }
    loaded.set(file, extra)
    const compiled = vm.compileFunction(readFileSync(file, 'utf8').replace(/^#!.*/, ''), ['exports', 'require', 'module', '__filename', '__dirname'], { filename: file })
    runCommonJs(file, extra, compiled, {})
    return extra.module.exports
  }
  const node = nodeRequire(id)
  Object.assign(require, { resolve: node.resolve, cache: node.cache, extensions: node.extensions, main: undefined })
  module.require = require
  run.call(module.exports, module.exports, require, module, id, dirname(id), importer(id, packages[id]?.[1] ?? {}))
  module.loaded = true
}

const exportsOf = record => {
  if (record.module) return record.module.exports
  // Node: `export { x as 'module.exports' }` decides what `require` returns.
  if ('module.exports' in record.namespace) return record.namespace['module.exports']
  if ('default' in record.namespace && !('__esModule' in record.namespace)) Object.defineProperty(record.namespace, '__esModule', { value: true })
  return record.namespace
}

const namespaceOf = record => (record.namespace ??= toNamespace(record.module.exports))

function importNow(id, specifier, imports) {
  const to = imports[specifier]
  if (to) return namespaceOf(load(to))
  if (natives.has(specifier)) return natives.get(specifier)
  if (isBuiltin(specifier)) return builtinNamespace(specifier)
  const error = new Error(`Cannot find package '${specifier}' imported from ${id}`)
  throw Object.assign(error, { code: 'ERR_MODULE_NOT_FOUND' })
}

/** `import()` inside a package. */
const importer = (id, imports) => async specifier => {
  specifier = String(specifier)
  if (specifier.startsWith('file:')) specifier = fileURLToPath(specifier)
  const to = imports[specifier] ?? (packages[specifier] && specifier)
  if (to) return packages[to][0] === 'native' ? import(pathToFileURL(to).href) : namespaceOf(load(to))
  if (isBuiltin(specifier)) return builtinNamespace(specifier)
  if (natives.has(specifier)) return natives.get(specifier)
  const file = nodeRequire(id).resolve(specifier)
  return packages[file] ? namespaceOf(load(file)) : import(pathToFileURL(file).href)
}

let packageScript
async function loadPackages(path) {
  const cache = `${path}.v8`
  packageScript = new vm.Script(readFileSync(path, 'utf8'), {
    filename: path,
    cachedData: existsSync(cache) ? readFileSync(cache) : undefined,
    importModuleDynamically: vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER,
  })
  const { preload, modules } = packageScript.runInThisContext()
  packages = modules
  for (const id of preload) {
    await import(pathToFileURL(id).href).then(namespace => natives.set(id, namespace), () => {})
  }
}

/** Keeps the functions that V8 already compiled. */
function savePackages(path) {
  const temporary = `${path}.v8.${process.pid}`
  writeFileSync(temporary, packageScript.createCachedData())
  renameSync(temporary, `${path}.v8`)
}

// Compiled decorators call these.
globalThis.babelHelpers = {
  decorate(decorators, target, key, descriptor) {
    const isMember = arguments.length >= 3
    let result = isMember ? (descriptor === null ? (descriptor = Object.getOwnPropertyDescriptor(target, key)) : descriptor) : target
    if (typeof Reflect.decorate === 'function') result = Reflect.decorate(decorators, target, key, descriptor)
    else for (const decorator of [...decorators].reverse()) result = (isMember ? decorator(target, key, result) : decorator(result)) || result
    if (isMember && result) Object.defineProperty(target, key, result)
    return result
  },
  decorateMetadata: (key, value) => Reflect.metadata?.(key, value),
  decorateParam: (index, decorator) => (target, key) => decorator(target, key, index),
}

// ---- What Vitest's worker asks its server ------------------------------------------------

const questions = new Map()
let lastQuestion = 0
const ask = message =>
  new Promise(answer => {
    questions.set(++lastQuestion, answer)
    send({ ...message, question: lastQuestion })
  })

function addModules(modules) {
  const evaluated = globalThis.__vitest_worker__?.evaluatedModules
  for (const module of modules) {
    const old = evaluated?.getModuleById(module.id)
    if (old) evaluated.invalidateModule(old)
    sources.set(module.id, module)
  }
}

function forget(ids) {
  const evaluated = globalThis.__vitest_worker__?.evaluatedModules
  for (const id of ids) {
    sources.delete(id)
    const old = evaluated?.getModuleById(id)
    if (old) evaluated.invalidateModule(old)
  }
}

function fetched(id) {
  const module = sources.get(id)
  if (module) {
    if (module.error) {
      const [line, column] = module.error_at ?? [1, 1]
      throw at(Object.assign(new Error(module.error), { name: 'SyntaxError' }), id, line, column)
    }
    const { code, map } = module
    const inline = map && setup.major < 5
    return {
      code: inline ? `${code}\n//# sourceMappingSource=vite-generated\n//# sourceMappingURL=data:application/json;base64,${Buffer.from(map).toString('base64')}\n` : code,
      sourceMap: map || undefined,
      file: id.split('?')[0],
      id,
      url: id,
      invalidate: false,
    }
  }
  if (packages[id]) return { externalize: id, type: 'module' }
}

/** Where in the project each load error comes from. Vite copies these errors without their stack. */
const places = new Map()
function at(error, path, line, column) {
  places.set(error.message, { path: toPath(path.split('?')[0]), line, column })
  return error
}

function notFound(id, importer) {
  const error = Object.assign(new Error(`Cannot find ${/^[./]/.test(id) ? 'module' : 'package'} '${id}'${importer ? ` imported from ${importer}` : ''}`), { code: 'ERR_MODULE_NOT_FOUND' })
  if (!importer || !existsSync(importer)) return error
  const lines = readFileSync(importer, 'utf8').split('\n')
  const line = lines.findIndex(text => /['"]/.test(text) && text.includes(id))
  return line < 0 ? error : at(error, importer, line + 1, lines[line].indexOf(id))
}

const target = id => (isBuiltin(id) ? { file: id, id, url: id.startsWith('node:') ? id : `node:${id}` } : { file: id.split('?')[0], id, url: id })

let file
let tasks = new Map()
let reported = new Set()

const server = {
  async fetch(id, importer) {
    id = id.replace(/^\/@id\//, '')
    const known = fetched(id)
    if (known) return known
    const { modules, target: to } = await ask({ type: 'load', id, importer: importer ?? null })
    addModules(modules)
    const now = to && fetched(to)
    if (now) return now
    if (to) return { externalize: isBuiltin(to) ? to : pathToFileURL(to).href, type: isBuiltin(to) ? 'builtin' : 'module' }
    throw notFound(id, importer)
  },
  async resolve(id, importer) {
    if (sources.has(id) || packages[id]) return target(id)
    const known = sources.get(importer)?.resolved[id]
    if (known) return target(known)
    const { modules, target: to } = await ask({ type: 'load', id, importer: importer ?? null })
    addModules(modules)
    return to ? target(to) : null
  },
  fetchWarmModules: () => ({}),
  onQueued() {
    keepGlobals()
  },
  onCollected([collected]) {
    file = collected
    tasks = new Map()
    const visit = task => {
      tasks.set(task.id, task)
      task.tasks?.forEach(visit)
    }
    visit(collected)
  },
  onTaskUpdate(_packs, events) {
    for (const [id, name] of events) if (name === 'test-finished' && tasks.has(id)) reportTest(tasks.get(id))
  },
  onUserConsoleLog({ type, content }) {
    emit({ type: 'log', stream: type, text: clean(content).trimEnd(), file: job.file })
  },
  onUnhandledError(error) {
    send({ type: 'unhandled', error: { path: job?.file.path ?? null, error: toError(error) } })
  },
  onTaskArtifactRecord: (_id, artifact) => artifact,
  getCountOfFailedTests: () => 0,
  resolveSnapshotPath: path => `${dirname(path)}${sep}__snapshots__${sep}${path.slice(dirname(path).length + 1)}.snap`,
}

// ---- Results -------------------------------------------------------------------------------

const toPath = path => relative(root, path).split(sep).join('/')

function toStack(error) {
  const place = places.get(error?.message)
  if (place) return [place]
  const frames = []
  for (const line of clean(error?.stack).split('\n')) {
    const found = /^\s*at (?:async )?(?:.*\()?((?:file:\/\/)?(?:\/|[A-Za-z]:[\\/])[^()]*?):(\d+):(\d+)\)?$/.exec(line)
    if (!found) continue
    const path = found[1].startsWith('file:') ? fileURLToPath(found[1]) : found[1]
    // Neither packages nor the engine can be fixed by the reader.
    if (/[\\/]node_modules[\\/]/.test(path) || path === setup.packages) continue
    frames.push({ path: toPath(path.split('?')[0]), line: Number(found[2]), column: Number(found[3]) })
  }
  return frames
}

function toError(error) {
  let message = clean(error?.message ?? error)
  for (let cause = error?.cause; cause; cause = cause.cause) message += `\nCaused by: ${clean(cause.message ?? cause)}`
  return {
    name: clean(error?.name ?? 'Error'),
    message,
    diff: error?.diff ? clean(error.diff) : null,
    stack: toStack(error),
  }
}

const toStatus = ({ result, mode }) =>
  result?.state === 'pass' ? 'passed' : result?.state === 'fail' ? 'failed' : mode === 'run' && result?.state === 'run' ? 'failed' : 'skipped'

function reportTest(test) {
  if (reported.has(test.id)) return
  reported.add(test.id)
  const path = [clean(test.name)]
  for (let suite = test.suite; suite && suite !== file; suite = suite.suite) path.unshift(clean(suite.name))
  const status = toStatus(test)
  emit({
    type: 'test_finished',
    file: job.file,
    test: {
      id: test.id,
      path,
      status,
      duration_ms: test.result?.duration ?? 0,
      flaky: status === 'passed' && (test.result?.retryCount ?? 0) > 0,
      errors: (test.result?.errors ?? []).map(toError),
    },
  })
}

function reportFile(failure) {
  for (const task of tasks.values()) if (task.type === 'test') reportTest(task)
  const errors = (file?.result?.errors ?? []).map(toError)
  if (failure) errors.push(toError(failure))
  emit({
    type: 'file_finished',
    file: job.file,
    status: errors.length > 0 ? 'failed' : file ? toStatus(file) : 'failed',
    errors,
    timings: {
      environment: job.environmentTime,
      setup: file?.setupDuration ?? 0,
      import: file?.collectDuration ?? 0,
      tests: file?.result?.duration ?? 0,
    },
  })
}

// ---- A clean process for each file -----------------------------------------------------------

let keptGlobals
let keptListeners
let timers = new Set()
let keptIntrinsics
let dirty = false

// A test can change what the language and Node give to everyone.
const INTRINSICS = [
  ...Object.getOwnPropertyNames(vm.runInNewContext('globalThis')).map(name => globalThis[name]),
  process,
  ...['fs', 'fs/promises', 'path', 'os', 'child_process', 'http', 'https', 'net', 'dns', 'crypto', 'timers', 'util', 'url', 'events', 'stream'].map(name => process.getBuiltinModule(name)),
  Object.getPrototypeOf([][Symbol.iterator]()),
  Object.getPrototypeOf(async () => {}),
  Object.getPrototypeOf(Uint8Array),
].flatMap(value => (typeof value === 'function' ? [value, value.prototype] : [value])).filter(value => value !== null && (typeof value === 'object' || typeof value === 'function') && value !== globalThis)

function descriptors(object) {
  const all = Object.getOwnPropertyDescriptors(object)
  // Node changes these by itself. Listeners have their own way back.
  if (object === process) for (const key of ['_events', '_eventsCount', '_maxListeners', '_exiting', 'exitCode', 'title']) delete all[key]
  return all
}
const same = (a, b) => a && b && Object.is(a.value, b.value) && a.get === b.get && a.set === b.set

/** Puts an object back. Returns whether something was different. */
function restore(object, kept) {
  let changed = false
  const now = descriptors(object)
  for (const key of Reflect.ownKeys(now)) {
    if (!(Object.hasOwn(kept, key))) {
      changed = true
      if (!Reflect.deleteProperty(object, key)) dirty = true
    }
  }
  for (const key of Reflect.ownKeys(kept)) {
    if (same(now[key], kept[key])) continue
    changed = true
    if (!Reflect.defineProperty(object, key, kept[key])) dirty = true
  }
  return changed
}

const listeners = () => new Map(process.eventNames().map(name => [name, process.rawListeners(name)]))

function keepGlobals() {
  // `timers` functions stay the real ones. These only remember what to stop later.
  timers = new Set()
  const track = (name, start) => {
    const tracked = { [name]: (...args) => {
      const timer = start(...args)
      timers.add(timer)
      return timer
    } }[name]
    if (start[promisify.custom]) Object.defineProperty(tracked, promisify.custom, { value: start[promisify.custom] })
    globalThis[name] = tracked
  }
  keptGlobals = new Map(Reflect.ownKeys(globalThis).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]))
  keptIntrinsics = INTRINSICS.map(object => [object, descriptors(object), Object.isExtensible(object)])
  if (globalThis.setTimeout === setTimeout) track('setTimeout', setTimeout)
  if (globalThis.setInterval === setInterval) track('setInterval', setInterval)
  // React schedules its work with this one.
  if (globalThis.setImmediate === setImmediate) track('setImmediate', setImmediate)
}

function restoreGlobals() {
  if (!keptGlobals) return
  vitestIndex.vi.useRealTimers()
  vitestIndex.vi.unstubAllGlobals()
  vitestIndex.vi.unstubAllEnvs()
  let changed = false
  for (const [object, kept, extensible] of keptIntrinsics) {
    changed = restore(object, kept) || changed
    if (extensible !== Object.isExtensible(object)) dirty = true
  }
  if (changed) syncBuiltinESMExports()
  for (const key of Reflect.ownKeys(globalThis)) {
    if (!keptGlobals.has(key)) Reflect.deleteProperty(globalThis, key)
  }
  for (const [key, old] of keptGlobals) {
    const now = Object.getOwnPropertyDescriptor(globalThis, key)
    if (!now || now.value !== old.value || now.get !== old.get || now.set !== old.set) Reflect.defineProperty(globalThis, key, old)
  }
  keptGlobals = undefined
  for (const timer of timers) {
    clearTimeout(timer)
    clearImmediate(timer)
  }
  timers.clear()
}

function restoreProcess(environment) {
  for (const key of Object.keys(process.env)) if (!(key in environment)) delete process.env[key]
  for (const key in environment) if (process.env[key] !== environment[key]) process.env[key] = environment[key]
  if (process.cwd() !== startFolder) process.chdir(startFolder)
  process.exitCode = undefined
  for (const name of process.eventNames()) {
    const kept = keptListeners?.get(name) ?? []
    for (const listener of process.rawListeners(name)) if (!kept.includes(listener)) process.off(name, listener)
  }
}

// ---- Driving Vitest's worker -------------------------------------------------------------------

let vitestWorker
/** Both the worker and its RPC client listen. */
const vitestListeners = new Set()
const toVitest = message => vitestListeners.forEach(listener => listener(message))
let finished
let context
let job

function fromVitest(message) {
  if (message.__vitest_worker_response__) return finished?.(message)
  if (message.t !== 'q') return
  const { i, m, a } = message
  Promise.resolve()
    .then(() => server[m]?.(...a))
    .then(
      r => i && toVitest({ t: 's', i, r }),
      e => i && toVitest({ t: 's', i, e }),
    )
}

const request = message =>
  new Promise(done => {
    finished = done
    toVitest({ __vitest_worker_request__: true, traces: { enabled: false }, ...message })
  })

function useOwnPackages(runner) {
  keptListeners = listeners()
  const { evaluator } = runner
  if (evaluator.milon) return
  evaluator.milon = true
  const native = evaluator.runExternalModule.bind(evaluator)
  evaluator.runExternalModule = async id => {
    if (!packages[id]) return native(id)
    if (packages[id][0] === 'native') return native(pathToFileURL(id).href)
    const namespace = namespaceOf(load(id))
    if (context.config.deps.interopDefault === false || id.endsWith('.mjs') || !('default' in namespace)) return namespace
    return interop(namespace)
  }
}

/** The same rules as Vitest for `import x from 'package'`. */
function interop(namespace) {
  let module = namespace
  let value = namespace.default
  const isObject = value !== null && (typeof value === 'object' || typeof value === 'function')
  if (isObject && value.__esModule) {
    module = value
    if ('default' in value) value = value.default
  }
  return new Proxy(module, {
    get: (target, key) => (key === 'default' ? value : (target[key] ?? value?.[key])),
    has: (target, key) => (key === 'default' ? value !== undefined : key in target || (value && key in Object(value))),
    getOwnPropertyDescriptor(target, key) {
      const own = Reflect.getOwnPropertyDescriptor(target, key)
      if (own) return own
      if (key === 'default' && value !== undefined) return { value, enumerable: true, configurable: true }
    },
  })
}

async function init(message) {
  setup = message
  root = message.root
  vitestRoot = message.vitest
  const config = deserialize(Buffer.from(message.config, 'base64'))
  config.isolate = true
  // Before anything loads and reads them.
  for (const [name, value] of Object.entries(message.env)) {
    if (value === null) delete process.env[name]
    else process.env[name] = value
  }
  const url = path => pathToFileURL(`${vitestRoot}/dist/${path}`).href
  const environment = message.environment
  const warm = ['jsdom', 'happy-dom'].includes(environment)
    ? import(pathToFileURL(createRequire(`${vitestRoot}/dist/x.js`).resolve(environment)).href).catch(() => {})
    : undefined
  ;[vitestWorker, vitestIndex] = await Promise.all([import(url('worker.js')), import(url('index.js')), warm])
  natives.set('vitest', vitestIndex)
  await loadPackages(message.packages)
  vitestWorker.init({
    post: fromVitest,
    on: listener => vitestListeners.add(listener),
    off: listener => vitestListeners.delete(listener),
    onModuleRunner: useOwnPackages,
    setup: value => void (context = value),
    runTests: (state, traces) => vitestWorker.runBaseTests('run', state, traces),
  })
  await request({
    type: 'start',
    poolId: message.worker,
    workerId: message.worker,
    options: { reportMemory: false },
    context: { environment: { name: environment, options: null }, config, pool: 'forks' },
  })
  send({ type: 'ready' })
}

async function run(message) {
  job = message
  file = undefined
  tasks = new Map()
  reported = new Set()
  loaded = new Map()
  const environmentVariables = { ...process.env }
  let teardown
  let failure
  emit({ type: 'file_started', file: job.file })
  try {
    addModules(job.modules)
    const { config } = context
    config.snapshotOptions.updateSnapshot = job.update ? 'all' : (setup.updateSnapshot ??= config.snapshotOptions.updateSnapshot)
    setup.pattern ??= [config.testNamePattern]
    config.testNamePattern = job.pattern ? new RegExp(job.pattern) : setup.pattern[0]
    context.environment = { name: setup.environment, options: job.environment_options }
    const startedAt = performance.now()
    teardown = await vitestWorker.setupEnvironment(context)
    job.environmentTime = performance.now() - startedAt
    const { error } = await request({
      type: 'run',
      context: { files: [{ filepath: job.path }], providedContext: deserialize(Buffer.from(setup.provided, 'base64')), environment: context.environment, workerId: setup.worker, invalidates: [] },
    })
    failure = error
  } catch (error) {
    failure = error
  }
  // Node reports a rejection that nobody handled only between two turns of its loop, and a
  // quick file can run in a single one.
  await new Promise(done => setImmediate(done))
  // Timers that are due can still fail the file.
  await new Promise(done => setTimeout(done, 1))
  reportFile(failure)
  try {
    restoreGlobals()
    await teardown?.()
  } catch (error) {
    server.onUnhandledError(error)
  }
  restoreProcess(environmentVariables)
  send({ type: 'done', memory: process.memoryUsage.rss(), dirty })
}

const actions = {
  init,
  run,
  forget: ({ ids }) => forget(ids),
  answer({ question, ...answer }) {
    questions.get(question)(answer)
    questions.delete(question)
  },
  cancel: () => toVitest({ t: 'q', m: 'onCancel', a: ['keyboard-input'] }),
  save_packages() {
    savePackages(setup.packages)
    send({ type: 'saved' })
  },
}

const input = createInterface({ input: process.stdin })
input.on('line', line => {
  const message = JSON.parse(line)
  Promise.resolve(actions[message.type](message)).catch(error => {
    send({ type: 'broken', message: clean(error?.stack ?? error) })
  })
})
// milon is gone. Do not outlive it.
input.on('close', () => exitProcess(1))

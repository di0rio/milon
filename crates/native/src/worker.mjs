// Runs test files inside Node, one after another. Rust finds, compiles and schedules them.
//
// The folder `runtime` holds the parts that a test sees, such as `vi` and `expect`. This file
// connects them to Rust, loads packages, and gives every test file a clean process without
// starting a new one.
import { randomUUID } from 'node:crypto'
import { existsSync, readFileSync, renameSync, rm, writeFileSync } from 'node:fs'
import { createRequire, isBuiltin, Module, syncBuiltinESMExports } from 'node:module'
import { Socket } from 'node:net'
import { isAbsolute, dirname, relative, resolve, sep } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { inspect, promisify, stripVTControlCharacters } from 'node:util'
import { deserialize } from 'node:v8'
import vm from 'node:vm'
import { isMainThread, parentPort } from 'node:worker_threads'
import { createConsole } from './runtime/console.mjs'
import { isPage, openEnvironment, populateGlobal } from './runtime/environment.mjs'
import { chai, createExpect, custom, follow, globalExpect, hooks } from './runtime/expect.mjs'
import * as vitest from './runtime/index.mjs'
import { watchLeaks } from './runtime/leaks.mjs'
import { compiledFiles, keepMapsInCode, Modules } from './runtime/modules.mjs'
import * as runner from './runtime/runner.mjs'
import { addSerializer, clearSerializers, setLocator, SnapshotFile } from './runtime/snapshot.mjs'
import * as spy from './runtime/spy.mjs'
import { framesOf, prepareStackTrace } from './runtime/stacks.mjs'
import { connect, vi } from './runtime/vi.mjs'

const { setTimeout, setInterval, setImmediate, clearTimeout, clearImmediate } = globalThis
const exitProcess = process.exit.bind(process)
const writeStdout = process.stdout.write.bind(process.stdout)
const startFolder = process.cwd()
// Orders come through the real one, which a test could read or pause. Tests get one that
// never says anything, as in Vitest. A thread gets its orders in another way.
const orders = process.stdin
if (isMainThread) {
  const silent = Object.assign(new Socket(), { fd: 0 })
  Object.defineProperty(process, 'stdin', { configurable: true, enumerable: true, get: () => silent })
  process.send = sendToNobody
}

// Some code asks whether it exists. In Vitest too, nobody listens to what a test sends.
function sendToNobody(...args) {
  const done = args.findLast(it => typeof it === 'function')
  if (done) process.nextTick(done, null)
  return true
}

// The leading newline ends any partial line that other code left on stdout.
const send = message => writeStdout(`\n\x1e${JSON.stringify(message)}\n`)
const emit = event => send({ type: 'event', event })
const clean = value => stripVTControlCharacters(String(value ?? ''))
// A test can throw any object, and `String` fails for the copies that Vitest makes of them.
const describe = value => (typeof value === 'object' && value ? inspect(value, { breakLength: Infinity }).replaceAll('[Object: null prototype] ', '') : value)

let setup
let root
/** The project's compiled files, by id. */
const sources = new Map()
/** What the addresses in code from Vite stand for. They mean the same in every file. */
const addresses = new Map()

// ---- Packages ----------------------------------------------------------------------------

let packages = {}
/** The same list is in `link` of `graph.rs`. */
const natives = new Map([
  ['vitest', vitest],
  ['@vitest/runner', runner],
  ['@vitest/spy', spy],
  ['vitest/suite', runner],
  ['vitest/environments', { populateGlobal }],
])
/** Filled again for each test file, so no package keeps state from another file. */
let loaded = new Map()

const nodeRequires = new Map()
function nodeRequire(id) {
  if (!nodeRequires.has(id)) nodeRequires.set(id, createRequire(id))
  return nodeRequires.get(id)
}

/** Resolves as Node does, and writes the path as the ids of `packages`. */
const toId = (id, specifier) => nodeRequire(id).resolve(specifier).split(sep).join('/')

/** Node never drops an ES module, so only a new process forgets it. */
function fromNode(id) {
  if (!isBuiltin(id) && !id.endsWith('.node')) dirty = true
}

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
  return Object.freeze(namespace)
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
function load(id, modules = loaded) {
  let record = modules.get(id)
  if (record) {
    if (record.failed) throw record.error
    return record
  }
  const [kind, imports, requires, run] = packages[id]
  record = { kind, namespace: null, module: null }
  modules.set(id, record)
  try {
    if (kind === 'native') {
      const value = requireNative(id)
      record.module = { exports: value }
      if (natives.has(id) || value?.[Symbol.toStringTag] === 'Module') {
        record.namespace = value
        fromNode(id)
      }
    } else if (kind === 'cjs') {
      runCommonJs(id, record, run, requires, modules)
    } else {
      const namespace = (record.namespace = Object.create(null, { [Symbol.toStringTag]: { value: 'Module' } }))
      const define = (name, get) => lazy(namespace, name, get)
      const exportAll = from => {
        for (const key of Object.keys(from)) if (key !== 'default' && !(key in namespace)) lazy(namespace, key, () => from[key])
      }
      run(namespace, importMeta(id), specifier => importNow(id, specifier, imports, modules), importer(id, imports, modules), exportAll, define)
      // As with Node, nothing can replace an export. `vi.spyOn` has to fail here too.
      Object.freeze(namespace)
    }
  } catch (error) {
    Object.assign(record, { failed: true, error })
    throw error
  }
  return record
}

function runCommonJs(id, record, run, requires, modules) {
  const module = Object.create(Module.prototype)
  Object.assign(module, { id, filename: id, path: dirname(id), exports: {}, loaded: false, children: [] })
  lazy(module, 'paths', () => Module._nodeModulePaths(dirname(id)))
  record.module = module
  if (modules === loaded) Module._cache[nodePath(id)] = module
  const require = specifier => {
    const to = requires[specifier]
    if (to) return modules === loaded ? requirePackage(to) : exportsOf(load(to, modules))
    if (isBuiltin(specifier) || natives.has(specifier)) return requireNative(id, specifier)
    // The path was built at run time, so Rust could not know it.
    const file = toId(id, specifier)
    if (packages[file]) return exportsOf(load(file, modules))
    if (!/\.c?js$/.test(file)) {
      const value = nodeRequire(id)(specifier)
      if (value?.[Symbol.toStringTag] === 'Module') fromNode(file)
      return value
    }
    if (modules.has(file)) return modules.get(file).module.exports
    let compiled
    try {
      compiled = vm.compileFunction(readFileSync(file, 'utf8').replace(/^#!.*/, ''), ['exports', 'require', 'module', '__filename', '__dirname'], { filename: file })
    } catch {
      // An ES module, or a mistake that Node explains better.
      fromNode(file)
      return nodeRequire(id)(specifier)
    }
    const extra = { kind: 'cjs' }
    modules.set(file, extra)
    try {
      runCommonJs(file, extra, compiled, {}, modules)
    } catch (error) {
      // Node runs it again the next time, and never gives a half of it.
      modules.delete(file)
      throw error
    }
    return extra.module.exports
  }
  const node = nodeRequire(id)
  Object.assign(require, { resolve: node.resolve, cache: node.cache, extensions: node.extensions, main: undefined })
  module.require = require
  try {
    run.call(module.exports, module.exports, require, module, id, dirname(id), importer(id, packages[id]?.[1] ?? {}, modules))
  } catch (error) {
    if (modules === loaded) delete Module._cache[nodePath(id)]
    throw error
  }
  module.loaded = true
}

/** Where Node would keep a file in `Module._cache`. */
const nodePath = id => (sep === '/' ? id : id.split('/').join(sep))

/** `require` of a package while a test file runs. Tests can change `require.cache`, as with Node. */
function requirePackage(id) {
  const path = nodePath(id)
  const cached = Module._cache[path]
  const known = loaded.get(id)
  if (known?.module && !known.failed && !cached) loaded.delete(id)
  // The environment has copies of its own, which stay for all files.
  else if (cached && cached !== known?.module && cached !== keptCache?.get(path)) {
    if (!isUntouched(cached)) return cached.exports
    // An ES module that Node loads imports this one. Node waits for the file in this record.
    cached.exports = exportsOf(load(id))
    cached.loaded = true
    return cached.exports
  }
  return exportsOf(load(id))
}

const isUntouched = ({ loaded, exports }) => loaded === false && Object.getPrototypeOf(exports ?? 0) === Object.prototype && Reflect.ownKeys(exports).length === 0

// Node's `require` in a file of the project would get a second copy of a package.
const nodeLoad = Module._load
Module._load = function (request, parent, isMain) {
  if (!keptGlobals || isBuiltin(request)) return nodeLoad.call(this, request, parent, isMain)
  let path
  try {
    path = Module._resolveFilename(request, parent, isMain)
  } catch {
    // Node explains it.
    return nodeLoad.call(this, request, parent, isMain)
  }
  const id = path.split(sep).join('/')
  if (packages[id] && packages[id][0] !== 'native') return requirePackage(id)
  const value = nodeLoad.call(this, request, parent, isMain)
  if (value?.[Symbol.toStringTag] === 'Module') fromNode(id)
  return value
}

const exportsOf = record => {
  if (record.module) return record.module.exports
  // Node: `export { x as 'module.exports' }` decides what `require` returns.
  if ('module.exports' in record.namespace) return record.namespace['module.exports']
  if (!('default' in record.namespace) || '__esModule' in record.namespace) return record.namespace
  // Half of a circle, which has no copy yet.
  if (Object.isExtensible(record.namespace)) return record.namespace
  // Node gives `require` an object of its own.
  return (record.required ??= Object.freeze(Object.create(null, { ...Object.getOwnPropertyDescriptors(record.namespace), __esModule: { value: true } })))
}

const namespaceOf = record => (record.namespace ??= toNamespace(record.module.exports))

function importNow(id, specifier, imports, modules) {
  // First, because a package can find a second copy of the test runtime.
  if (natives.has(specifier)) return natives.get(specifier)
  const to = imports[specifier]
  if (to) needsVitest(to)
  if (to) return namespaceOf(load(to, modules))
  if (isBuiltin(specifier)) return builtinNamespace(specifier)
  const error = new Error(`Cannot find package '${specifier}' imported from ${id}`)
  throw Object.assign(error, { code: 'ERR_MODULE_NOT_FOUND' })
}

/** `import()` inside a package. */
const importer = (id, imports, modules) => async specifier => {
  specifier = String(specifier)
  if (specifier.startsWith('file:')) specifier = fileURLToPath(specifier)
  if (natives.has(specifier)) return natives.get(specifier)
  const to = imports[specifier] ?? (packages[specifier] && specifier)
  if (to && packages[to][0] !== 'native') return namespaceOf(load(to, modules))
  if (!to && isBuiltin(specifier)) return builtinNamespace(specifier)
  const file = to ?? toId(id, specifier)
  if (!to && packages[file]) return namespaceOf(load(file, modules))
  fromNode(file)
  return import(pathToFileURL(file).href)
}

let packageScript
/** V8 only reads what the same version wrote. */
const compiledPackages = path => `${path}.${process.version}.v8`
async function loadPackages(path) {
  const cache = compiledPackages(path)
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

/**
 * jsdom and happy-dom are about 700 files, and reading them takes most of the time that a worker
 * needs to start. This copy stays for all the test files, apart from the one that tests import.
 */
const environmentModules = new Map()
let environmentPackage

function loadForEnvironment(name, ...older) {
  const from = environmentPackage ?? `${root}/x.js`
  for (const specifier of [name, ...older]) {
    const id = specifier === setup.environment && environmentPackage ? environmentPackage : tryToId(from, specifier)
    if (id && packages[id] && packages[id][0] !== 'native') return namespaceOf(load(id, environmentModules))
  }
  return import(environmentPackage && name === setup.environment ? pathToFileURL(environmentPackage).href : pathToFileURL(toId(from, name)).href)
}

function tryToId(id, specifier) {
  try {
    return toId(id, specifier)
  } catch {
    return undefined
  }
}

/** Keeps the functions that V8 already compiled. */
function savePackages(path) {
  const temporary = `${compiledPackages(path)}.${process.pid}`
  try {
    writeFileSync(temporary, packageScript.createCachedData())
    renameSync(temporary, compiledPackages(path))
  } catch {
    // Only a cache. On Windows another process can hold the file open, and then removing it
    // fails too. Without a callback that error would kill the worker.
    rm(temporary, { force: true }, () => {})
  }
}

// ---- What the worker asks Rust ------------------------------------------------------------

const questions = new Map()
let lastQuestion = 0
const ask = message =>
  new Promise(answer => {
    questions.set(++lastQuestion, answer)
    send({ ...message, question: lastQuestion })
  })

function addModules(modules) {
  for (const module of modules) {
    sources.set(module.id, module)
    for (const text in module.resolved) if (/^[/\0]/.test(text)) addresses.set(text, module.resolved[text])
  }
}

function forget(ids) {
  for (const id of ids) sources.delete(id)
}

/** What the test file used. Another file can have loaded it before, so Rust was not asked. */
const used = { modules: new Set(), files: new Set(), unclear: false }

/** Also has the files that Node.js loaded with `require`, so it comes before their cache is put back. */
function listUsed() {
  for (const id of Object.keys(Module._cache)) if (!keptCache?.has(id) && !/[\\/]node_modules[\\/]/.test(id)) used.files.add(id)
  return { modules: [...used.modules], files: [...used.files], unclear: used.unclear }
}

function fetched(id) {
  const module = sources.get(id)
  if (module) {
    used.modules.add(id)
    if (module.error) {
      const [line, column] = module.error_at ?? [1, 1]
      throw at(Object.assign(new Error(module.error), { name: module.error_name ?? 'SyntaxError' }), id, line, column)
    }
    return { id, code: module.code, sourceMap: module.map }
  }
  if (packages[id]) return { externalize: id }
}

/** Where in the project each load error comes from. */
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

const target = id => ({ id, file: id.split('?')[0] })

let file
let tasks = new Map()
let reported = new Set()
/** Names of the snapshots that no test of the file uses. */
let obsolete = []
/** Logs that show up only when their test fails. */
const quiet = new Map()

async function fetchModule(id, importer) {
  // Code from Vite asks by addresses of its server.
  const plain = id.replace(/^\/@id\//, '').replace('__x00__', '\0')
  id = addresses.get(id) ?? addresses.get(plain) ?? plain
  const known = fetched(id)
  if (known) return known
  let { modules, target: to } = await ask({ type: 'load', id, importer: importer ?? null })
  addModules(modules)
  // Vite looks for these from the project folder, as `importSource: './src/jsx'` needs.
  if (!to && id.startsWith('.')) {
    ;({ modules, target: to } = await ask({ type: 'load', id, importer: `${config.root}/index.html` }))
    addModules(modules)
  }
  const now = to && fetched(to)
  if (now) return now
  if (to) return { externalize: to }
  // A test can expect this, and the file can come later.
  used.unclear = true
  throw notFound(id, importer)
}

async function resolveModule(id, importer) {
  if (sources.has(id) || packages[id]) return target(id)
  const known = sources.get(importer)?.resolved[id]
  if (known) return target(known)
  const { modules, target: to } = await ask({ type: 'load', id, importer: importer ?? null })
  addModules(modules)
  return to ? target(to) : null
}

/** A module that Node or the package loader runs. */
async function loadExternal(id) {
  needsVitest(id)
  let namespace
  if (packages[id] && packages[id][0] !== 'native') namespace = namespaceOf(load(id))
  else {
    fromNode(id)
    // Nobody sees what this one imports.
    if (isAbsolute(id) && !/[\\/]node_modules[\\/]/.test(id)) used.unclear = true
    const url = isBuiltin(id) ? (id.startsWith('node:') ? id : `node:${id}`) : /^(data|https?):/.test(id) ? id : pathToFileURL(id).href
    namespace = await import(url)
  }
  return config.deps.interopDefault === false || id.endsWith('.mjs') || !('default' in namespace) ? namespace : interop(namespace)
}

/** What milon answers by itself instead of loading a package. */
function ownModule(url) {
  const name = /[\\/]node_modules[\\/]vitest[\\/]dist[\\/]index\.js$/.test(url) ? 'vitest' : url.replace(/^\/@id\//, '')
  return natives.has(name) ? () => natives.get(name) : undefined
}

function onLog(stream, content, owner) {
  if (setup.silent === 'yes') return
  const log = { type: 'log', stream, text: clean(content).trimEnd(), file: job.file }
  if (setup.silent === 'no') emit(log)
  else quiet.set(owner, [...(quiet.get(owner) ?? []), log])
}

const reportUnhandled = error => send({ type: 'unhandled', error: { path: job?.file.path ?? null, error: toError(error) } })

// ---- Results -------------------------------------------------------------------------------

const toPath = path => relative(root, path).split(sep).join('/')

function toStack(error) {
  const place = places.get(error?.message)
  if (place) return [place]
  // Neither packages nor milon, which is in such a folder too, can be fixed by the reader.
  return framesOf(clean(error?.stack)).filter(({ file }) => !/[\\/]node_modules[\\/]/.test(file)).map(({ file, line, column }) => ({ path: toPath(file), line, column }))
}

function toError(error) {
  let message = clean(describe(error?.message ?? error))
  const seen = new Set()
  for (let cause = error?.cause; cause && !seen.has(cause); cause = cause.cause) {
    seen.add(cause)
    message += `\nCaused by: ${clean(describe(cause.message ?? cause))}`
  }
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
  if (status === 'failed') printQuiet(test.id)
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
      kind: test.mode === 'todo' ? 'todo' : test.fails && status === 'passed' ? 'expected_failure' : 'usual',
      note: test.result?.note ? clean(test.result.note) : null,
      annotations: (test.annotations ?? []).map(({ type, message, location }) => ({
        kind: clean(type),
        message: clean(message),
        at: location ? { path: toPath(location.file), line: location.line, column: location.column } : null,
      })),
    },
  })
}

function printQuiet(id) {
  for (const log of quiet.get(id) ?? []) emit(log)
  quiet.delete(id)
}

function reportFile(failure) {
  // The file, and every `describe` in it: a hook can fail in any of them.
  const errors = [...tasks.values()].filter(task => task.type === 'suite').flatMap(suite => suite.result?.errors ?? []).map(toError)
  if (failure) errors.push(toError(failure))
  // The tests that it did not reach are skipped, and the file looks passed.
  if (job.cancelled && errors.length === 0 && file?.result?.state !== 'fail') {
    if (!file || [...tasks.values()].some(task => task.type === 'test' && toStatus(task) === 'skipped')) return send({ type: 'cut' })
  }
  for (const task of tasks.values()) if (task.type === 'test') reportTest(task)
  const status = errors.length > 0 ? 'failed' : file ? toStatus(file) : 'failed'
  if (status === 'failed') for (const task of tasks.values()) if (task.type === 'suite') printQuiet(task.id)
  emit({
    type: 'file_finished',
    file: job.file,
    status,
    errors,
    obsolete,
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
let keptObjects
let keptCache
let keptStateKeys
let keptTesters
let dirty = false

const isObject = value => value !== null && (typeof value === 'object' || typeof value === 'function')
/** These have settings that tests change, besides the events. */
const withSettings = [process, process.getBuiltinModule('cluster')]
/** Node changes the data of its streams and emitters by itself. */
const isEmitter = object => !withSettings.includes(object) && Boolean(Object.getOwnPropertyDescriptor(object, '_events')?.value)

function keep(objects, value) {
  // Restored elsewhere, or changed by Node.
  const skipped = [globalThis, process.env, process._events, process.moduleLoadList, Module._cache, Module._pathCache]
  if (!isObject(value) || objects.has(value) || skipped.includes(value) || ArrayBuffer.isView(value)) return
  objects.add(value)
  if (typeof value === 'function') keep(objects, Object.getOwnPropertyDescriptor(value, 'prototype')?.value)
}

// What a test can reach and change, collected before any project code runs.
const shared = new Set()
{
  const builtin = process.getBuiltinModule
  const roots = [
    // Reading creates them. `localStorage` prints a warning.
    ...Reflect.ownKeys(globalThis).filter(key => key !== 'localStorage' && key !== 'sessionStorage').map(key => globalThis[key]),
    process, process.stdin, process.stdout, process.stderr,
    ...['fs', 'fs/promises', 'path', 'os', 'child_process', 'http', 'https', 'net', 'dns', 'dns/promises', 'crypto', 'timers', 'timers/promises', 'util', 'url', 'events', 'stream', 'stream/promises', 'module', 'zlib', 'worker_threads', 'tls', 'buffer', 'perf_hooks', 'readline', 'readline/promises', 'assert', 'async_hooks', 'cluster', 'dgram', 'diagnostics_channel', 'http2', 'path/win32', 'querystring', 'stream/consumers', 'stream/web', 'string_decoder', 'tty', 'v8', 'vm'].map(builtin),
    // Behind getters, which the walk below does not call.
    builtin('http').globalAgent, builtin('https').globalAgent, globalThis.crypto.subtle, builtin('util').inspect.defaultOptions,
    ...[[], new Map(), new Set(), ''].map(it => Object.getPrototypeOf(it[Symbol.iterator]())),
    Object.getPrototypeOf(''.matchAll(/a/g)),
    Object.getPrototypeOf(async () => {}),
    ...[function* () {}, async function* () {}].flatMap(it => [Object.getPrototypeOf(it), Object.getPrototypeOf(it).prototype]),
    Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype),
    Object.getPrototypeOf(Uint8Array),
  ]
  for (const root of roots) {
    if (!isObject(root) || root === globalThis) continue
    keep(shared, root)
    // One level down, through plain values only: a getter can do anything.
    for (const { value } of Object.values(Object.getOwnPropertyDescriptors(root))) {
      if (!isEmitter(root) || typeof value === 'function') keep(shared, value)
    }
  }
}

function descriptors(object) {
  const all = Object.getOwnPropertyDescriptors(object)
  // Node changes these by itself. Listeners have their own way back.
  if (withSettings.includes(object)) for (const key of ['_events', '_eventsCount', '_maxListeners', '_exiting', 'exitCode', 'title']) delete all[key]
  return all
}
const same = (a, b) =>
  a && b && Object.is(a.value, b.value) && a.get === b.get && a.set === b.set && a.writable === b.writable && a.enumerable === b.enumerable && a.configurable === b.configurable

/**
 * Whether `restore` has nothing to do. Most files change nothing, and there are hundreds of
 * objects, so this makes no object with all descriptors. In doubt it says no.
 */
function isAsKept({ object, keys, olds }) {
  const now = Reflect.ownKeys(object)
  if (now.length !== keys.length) return false
  for (let index = 0; index < now.length; index++) {
    if (now[index] !== keys[index]) return false
    const old = olds[index]
    // Without one, Node changes it by itself.
    if (old && !same(Reflect.getOwnPropertyDescriptor(object, now[index]), old)) return false
  }
  return true
}

function keepObject(object) {
  const kept = descriptors(object)
  const keys = Reflect.ownKeys(object)
  const emitter = isEmitter(object)
  const olds = keys.map(key => (emitter && typeof kept[key]?.value !== 'function' ? undefined : kept[key]))
  return { object, kept, keys, olds, prototype: Object.getPrototypeOf(object), extensible: Object.isExtensible(object) }
}

/** Puts an object back. Returns whether something was different. */
function restore(entry) {
  if (isAsKept(entry)) return false
  const { object, kept } = entry
  let changed = false
  const now = descriptors(object)
  const emitter = isEmitter(object)
  for (const key of Reflect.ownKeys(now)) {
    if (!(Object.hasOwn(kept, key)) && (!emitter || typeof now[key].value === 'function')) {
      changed = true
      if (!Reflect.deleteProperty(object, key)) dirty = true
    }
  }
  for (const key of Reflect.ownKeys(kept)) {
    if (same(now[key], kept[key]) || (emitter && typeof kept[key].value !== 'function')) continue
    changed = true
    if (!Reflect.defineProperty(object, key, kept[key])) dirty = true
  }
  return changed
}

const matchersObject = () => globalThis[Symbol.for('$$jest-matchers-object')]

/** Runs once, before the first test file: everything shared is as new. */
function keepShared() {
  for (const value of [globalThis.console, globalExpect, vi, chai, chai.config, chai.expect, chai.Assertion, chai.util, custom, globalExpect.not, chai.expect.not, matchersObject().matchers]) keep(shared, value)
  keptObjects = [...shared].map(keepObject)
  keptCache = new Map(Object.entries(Module._cache))
  keptStateKeys = new Set(Reflect.ownKeys(globalExpect.getState()))
  keptTesters = matchersObject().customEqualityTesters.length
}

function restoreCache() {
  for (const [id, module] of Object.entries(Module._cache)) {
    // Addons cannot be loaded twice.
    if (keptCache.has(id) || id.endsWith('.node')) continue
    // jsdom and others load parts of themselves late.
    let parent = module.parent
    while (parent && keptCache.get(parent.filename) !== parent) parent = parent.parent
    if (!parent) delete Module._cache[id]
  }
  for (const [id, module] of keptCache) Module._cache[id] = module
  // Their `children` hold the dropped modules.
  nodeRequires.clear()
}

/** Remembers the settings that no property shows. Returns how to put them back. */
function keepSettings() {
  const events = process.getBuiltinModule('events')
  const dns = process.getBuiltinModule('dns')
  const [umask, title, maxListeners, order] = [process.umask(), process.title, events.defaultMaxListeners, dns.getDefaultResultOrder()]
  return () => {
    // A thread shares it with the process, and cannot change it.
    if (isMainThread) process.umask(umask)
    if (process.title !== title) process.title = title
    events.defaultMaxListeners = maxListeners
    dns.setDefaultResultOrder(order)
  }
}

/** Whether there is a new thing that keeps Node busy. */
function grew(before) {
  const left = [...before]
  // Each one in `before` pays for one of now.
  return process.getActiveResourcesInfo().some(type => !(left.includes(type) && left.splice(left.indexOf(type), 1)))
}

const listeners = () =>
  [process, process.stdin, process.stdout, process.stderr].map(on => [on, new Map(on.eventNames().map(name => [name, on.rawListeners(name)]))])

function keepGlobals() {
  if (!keptObjects) keepShared()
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
  if (globalThis.setTimeout === setTimeout) track('setTimeout', setTimeout)
  if (globalThis.setInterval === setInterval) track('setInterval', setInterval)
  // React schedules its work with this one.
  if (globalThis.setImmediate === setImmediate) track('setImmediate', setImmediate)
}

function restoreGlobals() {
  if (!keptGlobals) return
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.unstubAllEnvs()
  vi.restoreAllMocks()
  spy.forgetAll()
  let changed = false
  for (const entry of keptObjects) {
    const { object, prototype, extensible } = entry
    changed = restore(entry) || changed
    if (Object.getPrototypeOf(object) !== prototype && !Reflect.setPrototypeOf(object, prototype)) dirty = true
    if (extensible !== Object.isExtensible(object)) dirty = true
  }
  if (changed) syncBuiltinESMExports()
  restoreCache()
  matchersObject().customEqualityTesters.length = keptTesters
  const state = globalExpect.getState()
  for (const key of Reflect.ownKeys(state)) if (!keptStateKeys.has(key)) delete state[key]
  for (const key of Reflect.ownKeys(globalThis)) {
    if (!keptGlobals.has(key) && !Reflect.deleteProperty(globalThis, key)) dirty = true
  }
  for (const [key, old] of keptGlobals) {
    const now = Object.getOwnPropertyDescriptor(globalThis, key)
    if (!now || now.value !== old.value || now.get !== old.get || now.set !== old.set) dirty = !Reflect.defineProperty(globalThis, key, old) || dirty
  }
  keptGlobals = undefined
  for (const timer of timers) {
    clearTimeout(timer)
    clearImmediate(timer)
  }
  timers.clear()
}

// Node.js has them since version 25. The storage of a page is another one, and goes with it.
const sessionStorageOfNode = Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage')?.get
const clearStorage = globalThis.Storage?.prototype.clear

function restoreProcess(environment) {
  // `localStorage` is a file that the project asks for, so Vitest keeps it too.
  if (sessionStorageOfNode) clearStorage.call(sessionStorageOfNode.call(globalThis))
  for (const key of Object.keys(process.env)) if (!(key in environment)) delete process.env[key]
  for (const key in environment) if (process.env[key] !== environment[key]) process.env[key] = environment[key]
  if (process.cwd() !== startFolder) process.chdir(startFolder)
  process.exitCode = undefined
  if (isMainThread) process.send = sendToNobody
  for (const [emitter, kept] of keptListeners ?? []) {
    for (const name of emitter.eventNames()) {
      for (const listener of emitter.rawListeners(name)) if (!kept.get(name)?.includes(listener)) emitter.off(name, listener)
    }
  }
}

// ---- Running a file --------------------------------------------------------------------------

/** As the project wrote it. Each file gets a copy that tests can change. */
let baseConfig
let config
let job
let stopped = false

/** Then Vitest's own engine runs the tests. */
function unfit(what) {
  send({ type: 'unfit', what })
  throw new Error(`milon has no ${what}`)
}

/** What works only inside a worker of Vitest, such as `vitest/runtime`. Without the config and its tools. */
function needsVitest(id) {
  const name = /\/node_modules\/(vitest\/dist\/(?!(?:config|node|reporters|coverage)\.)[^/]+\.js|@vitest\/web-worker\/)/.exec(id)?.[1]
  if (name) unfit(name.replace('/dist', '').replace(/\.js$|\/$/, ''))
}

/** `import.meta.env`, where three names are true or false and not text. */
const FLAGS = ['DEV', 'PROD', 'SSR']
const metaEnv = new Proxy(process.env, {
  get: (_, key) => (typeof key !== 'string' ? undefined : FLAGS.includes(key) ? Boolean(process.env[key]) : process.env[key]),
  set(_, key, value) {
    if (typeof key === 'string') process.env[key] = FLAGS.includes(key) ? (value ? '1' : '') : value
    return true
  },
})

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

// ---- Coverage ------------------------------------------------------------------------------

let counter
/** V8 counts all the time, because after a stop it forgets the branches of compiled code. */
async function startCounting() {
  const { Session } = await import('node:inspector/promises')
  counter = new Session()
  counter.connect()
  await counter.post('Profiler.enable')
  await counter.post('Profiler.startPreciseCoverage', { callCount: true, detailed: true })
}

/** Writes what this file ran, in the form that the coverage report reads. */
async function saveCounts() {
  const { result } = await counter.post('Profiler.takePreciseCoverage')
  const starts = compiledFiles()
  const own = result.filter(({ url }) => url.startsWith('file://') && !url.includes('/node_modules/'))
  for (const entry of own) entry.startOffset = starts.get(fileURLToPath(entry.url).split(sep).join('/'))?.startOffset ?? 0
  const path = resolve(setup.coverage, `coverage-${randomUUID()}.json`)
  writeFileSync(path, JSON.stringify({ result: own }))
  const environment = isPage(setup.environment) ? 'client' : 'ssr'
  // Before Vitest 5, the report wants the counts and not the name of a file.
  send({ type: 'measured', measured: { testFiles: [job.path], environment, projectName: config.name, coverage: path } })
}

// ---- Debugger ------------------------------------------------------------------------------

let breakpoints
/** Opens the port, and waits there until a debugger comes. Then it stops in each test file. */
async function openDebugger({ host, port, waits, stops }) {
  const inspector = await import('node:inspector')
  // The next files of this process keep the debugger.
  if (!inspector.url()) {
    keepMapsInCode()
    inspector.open(port, host, waits)
  }
  if (!stops) return
  if (!breakpoints) {
    breakpoints = new inspector.Session()
    breakpoints.connect()
    breakpoints.post('Debugger.enable')
  }
  breakpoints.post('Debugger.setBreakpointByUrl', { lineNumber: 0, url: pathToFileURL(job.path).href })
}

/** Tells the debugger that this process ends. Otherwise it only sees a lost connection. */
async function closeDebugger() {
  if (!baseConfig?.debugger) return
  breakpoints?.disconnect()
  ;(await import('node:inspector')).close()
}

// ---- Orders of Rust ------------------------------------------------------------------------

async function init(message) {
  setup = message
  root = message.root
  baseConfig = deserialize(Buffer.from(message.config, 'base64'))
  // Before anything loads and reads them.
  for (const [name, value] of Object.entries(message.env)) {
    if (value === null) delete process.env[name]
    else process.env[name] = value
  }
  process.env.SSR = isPage(message.environment) ? '' : '1'
  process.env.VITEST_POOL_ID = process.env.VITEST_WORKER_ID = String(message.worker)
  process.exit = (code = process.exitCode || 0) => {
    throw new Error(`process.exit unexpectedly called with "${code}"${job ? ` (test file: ${job.path})` : ''}`)
  }
  for (const name of ['uncaughtException', 'unhandledRejection']) {
    // A listener of the project takes care of it.
    process.on(name, error => process.listenerCount(name) > 1 || reportUnhandled(error))
  }
  Error.prepareStackTrace = prepareStackTrace
  setLocator(stack => framesOf(stack).find(({ file }) => !/[\\/]node_modules[\\/]/.test(file)))
  Object.assign(chai.config, baseConfig.chaiConfig)
  hooks.currentTest = runner.getCurrentTest
  hooks.unfit = unfit
  hooks.reads = path => used.files.add(path)
  if (isPage(message.environment)) {
    // `require` of a stylesheet or an image, which only a bundler understands.
    for (const type of ['css', 'scss', 'sass', 'less']) Module._extensions[`.${type}`] = module => (module.exports = '')
    for (const type of 'apng bmp png jpg jpeg jfif pjpeg pjp gif svg ico webp avif mp4 webm ogg mp3 wav flac aac opus mov m4a vtt woff woff2 eot ttf otf webmanifest pdf txt'.split(' ')) {
      Module._extensions[`.${type}`] = (module, path) => (module.exports = path)
    }
  }
  if (message.coverage) await startCounting()
  await loadPackages(message.packages)
  environmentPackage = message.environment_package
  if (environmentPackage) await loadForEnvironment(message.environment)
  dirty = false
  if (!baseConfig.disableConsoleIntercept) globalThis.console = createConsole(() => runner.getCurrentTask()?.id, onLog)
  if (baseConfig.globals) for (const name of GLOBALS) globalThis[name] = vitest[name]
  keptListeners = listeners()
  send({ type: 'ready', compiled: packageScript.cachedDataRejected === false })
}

const GLOBALS = ['suite', 'test', 'describe', 'it', 'chai', 'expect', 'assert', 'expectTypeOf', 'assertType', 'vitest', 'vi', 'beforeAll', 'afterAll', 'beforeEach', 'afterEach', 'onTestFinished', 'onTestFailed', 'aroundEach', 'aroundAll']

/** What the config says about each file, before its tests. */
async function useConfig(modules) {
  const { snapshotSerializers = [], diff } = config
  const read = async (path, what, isRight) => {
    const { default: value } = await modules.import(path)
    if (!isRight(value)) throw new TypeError(`invalid ${what} ${path}. It must export an object as default`)
    return value
  }
  clearSerializers()
  const all = await Promise.all(snapshotSerializers.map(path => read(path, 'snapshot serializer', it => typeof it?.test === 'function' && (it.serialize ?? it.print))))
  all.forEach(addSerializer)
  hooks.diff = typeof diff === 'string' ? await read(diff, 'diff config file', it => it && typeof it === 'object') : diff
  hooks.poll = config.expect?.poll ?? {}
  follow(config.version)
  spy.inheritPrototypes(config.major >= 5)
  if (config.major < 5) delete vi.when
}

const noAssertions = () => ({ assertionCalls: 0, isExpectingAssertions: false, isExpectingAssertionsError: null, expectedAssertionsNumber: null, expectedAssertionsNumberErrorGen: null })

/** What the runner asks of the worker while a file runs. */
function eventsOf(modules) {
  const locals = new WeakMap()
  const unasserted = new WeakMap()
  return {
    async load(path) {
      await modules.import(path)
    },
    async collected(collected) {
      file = collected
      const visit = task => {
        tasks.set(task.id, task)
        task.tasks?.forEach(visit)
      }
      visit(file)
      const { updateSnapshot, snapshotFormat, expand } = config.snapshotOptions
      const snapshotPath = `${dirname(job.path)}/__snapshots__/${job.path.slice(dirname(job.path).length + 1)}.snap`
      file.snapshots = await SnapshotFile.open({ testPath: job.path, snapshotPath, update: updateSnapshot, format: snapshotFormat, expand, major: config.major })
      globalExpect.setState({ snapshotState: file.snapshots })
    },
    cancelled: () => stopped,
    inject: vitest.inject,
    locate: error => framesOf(error.stack).find(({ file }) => file === job.path),
    extendContext(context, test) {
      // Made here, because its stack shows where the test is.
      if (config.expect?.requireAssertions) unasserted.set(test, new Error('expected any number of assertion, but got none'))
      Object.defineProperty(context, 'expect', {
        configurable: true,
        get() {
          if (!locals.has(test)) locals.set(test, createExpect(test))
          return locals.get(test)
        },
      })
      Object.defineProperty(context, '_local', { get: () => locals.has(test) })
      Object.defineProperty(context, 'bench', { get: () => unfit('benchmarks inside of tests') })
    },
    beforeTry(test) {
      if (config.restoreMocks) vi.restoreAllMocks()
      if (config.mockReset) vi.resetAllMocks()
      if (config.clearMocks) vi.clearAllMocks()
      if (config.unstubEnvs) vi.unstubAllEnvs()
      if (config.unstubGlobals) vi.unstubAllGlobals()
      file.snapshots.clear(test.fullTestName, test.id)
      globalExpect.setState({ ...noAssertions(), currentTestName: test.fullTestName })
      locals.get(test)?.setState(noAssertions())
    },
    afterTry(test) {
      const state = (locals.get(test) ?? globalExpect).getState()
      if (state.expectedAssertionsNumber !== null && state.assertionCalls !== state.expectedAssertionsNumber) throw state.expectedAssertionsNumberErrorGen()
      if (state.isExpectingAssertions && state.assertionCalls === 0) throw state.isExpectingAssertionsError
      if (config.expect?.requireAssertions && state.assertionCalls === 0) throw unasserted.get(test)
    },
    async finished(test) {
      reportTest(test)
      if (!setup.bail || stopped || test.result?.state !== 'fail') return
      const { failures } = await ask({ type: 'failures' })
      if (failures < setup.bail) return
      stopped = true
      send({ type: 'bail' })
    },
  }
}

async function saveSnapshots() {
  for (const test of tasks.values()) if (test.type === 'test' && test.mode === 'skip') file.snapshots.skip(test.fullTestName)
  const { unchecked, uncheckedKeys } = await file.snapshots.save()
  obsolete = uncheckedKeys.map(clean)
  if (config.snapshotOptions.updateSnapshot !== 'none' || !unchecked) return
  const list = uncheckedKeys.map(key => `· ${key}\n`).join('')
  file.result.state = 'fail'
  ;(file.result.errors ??= []).push(new Error(`Obsolete snapshots found when no snapshot update is expected.\n${list}`))
}

async function runTests() {
  // Vitest reads it from here, and so do some packages.
  globalThis.__vitest_worker__ = { config, filepath: job.path, environment: { name: setup.environment }, metaEnv, get current() { return runner.getCurrentTask() } }
  if (config.definesScript) vm.runInThisContext(`(() => {\n${config.definesScript}})()`, { filename: 'milon:defines' })
  Object.assign(globalThis, config.defines)
  keepGlobals()
  const options = {
    fetch: fetchModule, resolve: resolveModule, external: loadExternal, own: ownModule, env: metaEnv, root: config.root, testFile: job.path,
    metaDefines: globalThis.__vitest_worker__.metaDefines, interop: config.deps.interopDefault !== false, isPackage: path => /[\\/]node_modules[\\/]/.test(path),
  }
  const modules = new Modules(options)
  connect({ modules, config, env: metaEnv })
  globalExpect.setState({ environment: setup.environment })
  await useConfig(new Modules(options))
  const collectLeaks = config.detectAsyncLeaks ? watchLeaks(job.path) : undefined
  file = await runner.runFile({ path: job.path, tags: job.tags, lines: job.lines, pattern: job.pattern ? new RegExp(job.pattern) : config.testNamePattern, config, events: eventsOf(modules) })
  if (file.started && file.mode !== 'skip' && file.snapshots) await saveSnapshots()
  const leaks = (await collectLeaks?.()) ?? []
  const texts = leaks.map(({ type, stack }) => {
    const [at] = toStack({ stack })
    return at && `${type} leaking in ${job.file.path} at ${at.path}:${at.line}:${at.column}`
  })
  for (const message of new Set(texts)) if (message) emit({ type: 'warning', message })
  if (setup.coverage) await saveCounts()
}

async function run(message) {
  job = message
  file = undefined
  stopped = false
  tasks = new Map()
  reported = new Set()
  obsolete = []
  quiet.clear()
  used.modules.clear()
  used.files.clear()
  used.unclear = false
  loaded = new Map()
  if (baseConfig.debugger) await openDebugger(baseConfig.debugger)
  const environmentVariables = { ...process.env }
  const restoreSettings = keepSettings()
  const resources = process.getActiveResourcesInfo()
  config = { ...baseConfig, snapshotOptions: { ...baseConfig.snapshotOptions } }
  if (job.update) config.snapshotOptions.updateSnapshot = 'all'
  if (job.lines.length > 0) config.includeTaskLocation = true
  let teardown
  let failure
  emit({ type: 'file_started', file: job.file })
  try {
    addModules(job.modules)
    // A copy for each file, because tests can change it.
    vitest.provide(deserialize(Buffer.from(setup.provided, 'base64')))
    Object.assign(metaEnv, config.env)
    const startedAt = performance.now()
    teardown = await openEnvironment(setup.environment, job.environment_options ?? config.environmentOptions ?? {}, loadForEnvironment)
    job.environmentTime = performance.now() - startedAt
    await runTests()
  } catch (error) {
    failure = error
  }
  // Node reports a rejection that nobody handled only between two turns of its loop, and a
  // quick file can run in a single one.
  await new Promise(done => setImmediate(done))
  // Timers that are due can still fail the file.
  await new Promise(done => setTimeout(done, 1))
  reportFile(failure)
  const uses = setup.tells_uses ? listUsed() : undefined
  try {
    restoreGlobals()
    await teardown?.()
  } catch (error) {
    reportUnhandled(error)
  }
  restoreProcess(environmentVariables)
  restoreSettings()
  // What is still open can act on the next file. Closing takes a few turns.
  for (let turn = 0; turn < 3 && grew(resources); turn++) await new Promise(done => setImmediate(done))
  if (grew(resources)) dirty = true
  // Another process takes its place, and needs the port.
  if (dirty) await closeDebugger()
  // Not before `grew`, which would count a message on its way as something that the tests left open.
  send({ type: 'done', memory: process.memoryUsage.rss(), dirty, uses })
}

function answer({ question, ...answer }) {
  questions.get(question)(answer)
  questions.delete(question)
}

const actions = {
  init,
  run,
  forget: ({ ids }) => forget(ids),
  answer,
  failures: answer,
  cancel() {
    if (job) job.cancelled = stopped = true
    runner.cancel()
  },
  save_packages() {
    savePackages(setup.packages)
    send({ type: 'saved' })
  },
  close,
}

async function close() {
  await closeDebugger()
  exitProcess(0)
}

function obey(line) {
  const message = JSON.parse(line)
  Promise.resolve(actions[message.type](message)).catch(error => {
    send({ type: 'broken', message: clean(error?.stack ?? error) })
  })
}
if (isMainThread) {
  // When it closes, milon is gone. Do not outlive it.
  createInterface({ input: orders }).on('line', obey).on('close', () => exitProcess(1))
} else {
  parentPort.on('message', obey)
}

// Runs test files inside Node, one after another. Rust finds, compiles and schedules them.
//
// Vitest's own worker code runs the tests, so `vi`, `expect`, hooks and snapshots are the
// real ones. This file answers what that code would ask Vitest's server, loads packages,
// and gives every test file a clean process without starting a new one.
import { existsSync, readFileSync, renameSync, rm, writeFileSync } from 'node:fs'
import { createRequire, isBuiltin, Module, syncBuiltinESMExports } from 'node:module'
import { Socket } from 'node:net'
import { dirname, relative, sep } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { promisify, stripVTControlCharacters } from 'node:util'
import { deserialize } from 'node:v8'
import vm from 'node:vm'
import { isMainThread, parentPort } from 'node:worker_threads'

process.execArgv = []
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
}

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
/** What the addresses in code from Vite stand for. They mean the same in every file. */
const addresses = new Map()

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

/** Resolves as Node does, and writes the path as the ids of `packages`. */
const toId = (id, specifier) => nodeRequire(id).resolve(specifier).split(sep).join('/')

/** Node never drops an ES module, so only a new process forgets it. Vitest is meant to stay. */
function fromNode(id) {
  if (!isBuiltin(id) && !id.endsWith('.node') && !/[\\/]node_modules[\\/]@?vitest[\\/]/.test(id)) dirty = true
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
  else if (cached && cached !== known?.module && cached !== keptCache?.get(path)) return cached.exports
  return exportsOf(load(id))
}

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
  if ('default' in record.namespace && !('__esModule' in record.namespace)) Object.defineProperty(record.namespace, '__esModule', { value: true })
  return record.namespace
}

const namespaceOf = record => (record.namespace ??= toNamespace(record.module.exports))

function importNow(id, specifier, imports, modules) {
  // First, because a package can find a second copy of the test runtime.
  if (natives.has(specifier)) return natives.get(specifier)
  const to = imports[specifier]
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
 * needs to start. Vitest imports them by itself, and finds this copy. It stays for all the test
 * files.
 */
async function loadEnvironment(id) {
  try {
    // Node.js 22.12 cannot take an ES module from here.
    if (packages[id][0] === 'esm' && !Module.registerHooks) return await import(pathToFileURL(id).href)
    const record = load(id, new Map())
    if (record.module) Module._cache[fileURLToPath(pathToFileURL(id))] = record.module
    else await giveToNode(id, record.namespace)
  } catch {
    // Node loads it, and reports what is wrong with it.
  } finally {
    dirty = false
  }
}

/** Makes `namespace` what Node imports for this ES module. */
async function giveToNode(id, namespace) {
  const { href } = pathToFileURL(id)
  const names = Object.keys(namespace)
  const source = `const it = process.milon;${names.map((name, index) => `const _${index} = it[${JSON.stringify(name)}];export { _${index} as ${JSON.stringify(name)} };`).join('')}`
  const hooks = Module.registerHooks({
    load: (url, context, next) => (url === href ? { format: 'module', source, shortCircuit: true } : next(url, context)),
  })
  process.milon = namespace
  try {
    await import(href)
  } finally {
    delete process.milon
    hooks.deregister()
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

// Compiled decorators call these.
globalThis.babelHelpers = {
  decorate(decorators, target, key, descriptor) {
    const isMember = arguments.length >= 3
    // `decorateMetadata` gives nothing without the `reflect-metadata` package.
    decorators = decorators.filter(Boolean)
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
    for (const text in module.resolved) if (/^[/\0]/.test(text)) addresses.set(text, module.resolved[text])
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
      throw at(Object.assign(new Error(module.error), { name: module.error_name ?? 'SyntaxError' }), id, line, column)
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
/** Names of the snapshots that no test of the file uses. */
let obsolete = []
/** Logs that show up only when their test fails. */
const quiet = new Map()

const server = {
  async fetch(id, importer) {
    // Code from Vite asks by addresses of its server.
    const plain = id.replace(/^\/@id\//, '').replace('__x00__', '\0')
    id = addresses.get(id) ?? addresses.get(plain) ?? plain
    const known = fetched(id)
    if (known) return known
    let { modules, target: to } = await ask({ type: 'load', id, importer: importer ?? null })
    addModules(modules)
    // Vite looks for these from the project folder, as `importSource: './src/jsx'` needs.
    if (!to && id.startsWith('.')) {
      ;({ modules, target: to } = await ask({ type: 'load', id, importer: `${context.config.root}/index.html` }))
      addModules(modules)
    }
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
  onUserConsoleLog({ type, content, taskId }) {
    if (setup.silent === 'yes') return
    const log = { type: 'log', stream: type, text: clean(content).trimEnd(), file: job.file }
    if (setup.silent === 'no') emit(log)
    else quiet.set(taskId, [...(quiet.get(taskId) ?? []), log])
  },
  onAsyncLeaks(leaks) {
    const texts = leaks.map(({ type, stack }) => {
      const [at] = toStack({ stack })
      return at && `${type} leaking in ${job.file.path} at ${at.path}:${at.line}:${at.column}`
    })
    for (const message of new Set(texts)) if (message) emit({ type: 'warning', message })
  },
  snapshotSaved({ uncheckedKeys }) {
    obsolete = uncheckedKeys.map(clean)
  },
  onUnhandledError(error) {
    send({ type: 'unhandled', error: { path: job?.file.path ?? null, error: toError(error) } })
  },
  onTaskArtifactRecord: (_id, artifact) => artifact,
  async getCountOfFailedTests() {
    // Vitest sends results in batches. It asks after a failure, which it counts by itself.
    const untold = [...tasks.values()].filter(task => task.type === 'test' && task.result?.state === 'fail' && !reported.has(task.id))
    const { failures } = await ask({ type: 'failures' })
    return failures + untold.length - 1
  },
  onCancel: () => send({ type: 'bail' }),
  onAfterSuiteRun({ coverage, ...rest }) {
    // Vitest 5 writes the file by itself.
    const inline = typeof coverage !== 'string'
    const path = inline ? `${setup.coverage}/${setup.worker}-${++lastQuestion}.json` : coverage
    if (inline) writeFileSync(path, JSON.stringify(coverage))
    send({ type: 'measured', measured: { ...rest, coverage: path, inline } })
  },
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
    // Neither packages nor the engine, which is in such a folder too, can be fixed by the reader.
    if (/[\\/]node_modules[\\/]/.test(path)) continue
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
  // Vitest marks the tests it did not reach as skipped, and the file as passed.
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
/** The jsdom environment of Vitest replaces it and leaves that, because its process ends. */
const originalRequest = Object.getOwnPropertyDescriptor(globalThis, 'Request')

const isObject = value => value !== null && (typeof value === 'object' || typeof value === 'function')
/** Node changes the data of its streams and emitters by itself. */
const isEmitter = object => object !== process && Boolean(Object.getOwnPropertyDescriptor(object, '_events')?.value)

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
    // Reading creates them. Storage prints a warning.
    ...Reflect.ownKeys(globalThis).filter(key => !/Storage$/.test(String(key))).map(key => globalThis[key]),
    process, process.stdin, process.stdout, process.stderr,
    ...['fs', 'fs/promises', 'path', 'os', 'child_process', 'http', 'https', 'net', 'dns', 'dns/promises', 'crypto', 'timers', 'timers/promises', 'util', 'url', 'events', 'stream', 'stream/promises', 'module', 'zlib', 'worker_threads', 'tls', 'buffer', 'perf_hooks', 'readline', 'assert'].map(builtin),
    // Behind getters, which the walk below does not call.
    builtin('http').globalAgent, builtin('https').globalAgent, globalThis.crypto.subtle, builtin('util').inspect.defaultOptions,
    Object.getPrototypeOf([][Symbol.iterator]()),
    Object.getPrototypeOf(async () => {}),
    Object.getPrototypeOf(function* () {}),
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

// Vitest keeps this one to batch task updates. Its timer can outlive a file, and is no leak.
globalThis.setTimeout = Object.assign((callback, ...rest) => {
  const timer = setTimeout(callback, ...rest)
  // Versions 4.1, 5.0 and 5.1 each pass a different callback.
  return callback.name === 'bound call' || /pendingCall|call\.bind\(this\)/.test(callback) ? timer.unref() : timer
}, { [promisify.custom]: setTimeout[promisify.custom] })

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

// Vitest cannot remove a serializer, so the ones that tests add live here.
const serializers = []
const serializerFor = value => serializers.find(serializer => serializer.test(value))
const fileSerializers = {
  test: value => serializerFor(value) !== undefined,
  serialize(value, config, indentation, depth, refs, printer) {
    const serializer = serializerFor(value)
    if (serializer.serialize) return serializer.serialize(value, config, indentation, depth, refs, printer)
    // The older form of a plugin, called the way `pretty-format` calls it.
    const indent = indentation + config.indent
    return serializer.print(
      value,
      child => printer(child, config, indentation, depth, refs),
      text => indent + text.replace(/\n/g, `\n${indent}`),
      { edgeSpacing: config.spacingOuter, min: config.min, spacing: config.spacingInner },
      config.colors,
    )
  },
}

const matchersObject = () => globalThis[Symbol.for('$$jest-matchers-object')]

/** Runs once, before the first test file: everything shared is as new. */
function keepShared() {
  globalThis.setTimeout = setTimeout
  const { expect, vi, chai } = vitestIndex
  const addSerializer = expect.addSnapshotSerializer
  expect.addSnapshotSerializer = chai.expect.addSnapshotSerializer = serializer => {
    // Added again for each file, to come before the ones from the config.
    if (serializers.length === 0) addSerializer.call(expect, fileSerializers)
    serializers.unshift(serializer)
  }
  for (const value of [globalThis.console, expect, vi, chai, chai.config, chai.Assertion, chai.util, matchersObject().matchers]) keep(shared, value)
  keptObjects = [...shared].map(object => [object, descriptors(object), Object.isExtensible(object)])
  keptCache = new Map(Object.entries(Module._cache))
  keptStateKeys = new Set(Reflect.ownKeys(expect.getState()))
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
  vitestIndex.vi.useRealTimers()
  vitestIndex.vi.unstubAllGlobals()
  vitestIndex.vi.unstubAllEnvs()
  let changed = false
  for (const [object, kept, extensible] of keptObjects) {
    changed = restore(object, kept) || changed
    if (extensible !== Object.isExtensible(object)) dirty = true
  }
  if (changed) syncBuiltinESMExports()
  restoreCache()
  serializers.length = 0
  matchersObject().customEqualityTesters.length = keptTesters
  const state = vitestIndex.expect.getState()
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

function restoreProcess(environment) {
  for (const key of Object.keys(process.env)) if (!(key in environment)) delete process.env[key]
  for (const key in environment) if (process.env[key] !== environment[key]) process.env[key] = environment[key]
  if (process.cwd() !== startFolder) process.chdir(startFolder)
  process.exitCode = undefined
  for (const [emitter, kept] of keptListeners ?? []) {
    for (const name of emitter.eventNames()) {
      for (const listener of emitter.rawListeners(name)) if (!kept.get(name)?.includes(listener)) emitter.off(name, listener)
    }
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
    if (!packages[id] || packages[id][0] === 'native') {
      fromNode(id)
      return native(packages[id] ? pathToFileURL(id).href : id)
    }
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

/**
 * Vitest starts and stops counting for each file, because each one gets a new process. When it
 * stops, V8 forgets the branches of all code that it compiled, and this process uses that code
 * again. Without a stop, every result still begins at zero.
 */
async function countAllTheTime() {
  const path = createRequire(`${vitestRoot}/dist/x.js`).resolve('@vitest/coverage-v8')
  const { default: provider } = await import(pathToFileURL(path).href)
  const start = provider.startCoverage.bind(provider)
  provider.startCoverage = options => start({ ...options, isolate: false })
  provider.stopCoverage = () => {}
}

async function init(message) {
  setup = message
  root = message.root
  vitestRoot = message.vitest
  const config = deserialize(Buffer.from(message.config, 'base64'))
  config.isolate = true
  config.bail = message.bail
  config.coverage = { ...config.coverage, enabled: Boolean(message.coverage), coverageFilesDirectory: message.coverage }
  // Before anything loads and reads them.
  for (const [name, value] of Object.entries(message.env)) {
    if (value === null) delete process.env[name]
    else process.env[name] = value
  }
  const url = path => pathToFileURL(`${vitestRoot}/dist/${path}`).href
  ;[vitestWorker, vitestIndex] = await Promise.all([import(url('worker.js')), import(url('index.js'))])
  natives.set('vitest', vitestIndex)
  if (message.coverage) await countAllTheTime()
  await loadPackages(message.packages)
  if (message.environment_package) await loadEnvironment(message.environment_package)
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
    context: { environment: { name: message.environment, options: null }, config, pool: isMainThread ? 'forks' : 'threads' },
  })
  send({ type: 'ready', compiled: packageScript.cachedDataRejected === false })
}

async function run(message) {
  job = message
  file = undefined
  tasks = new Map()
  reported = new Set()
  obsolete = []
  quiet.clear()
  loaded = new Map()
  const environmentVariables = { ...process.env }
  const restoreSettings = keepSettings()
  const resources = process.getActiveResourcesInfo()
  let teardown
  let failure
  emit({ type: 'file_started', file: job.file })
  try {
    addModules(job.modules)
    const { config } = context
    config.snapshotOptions.updateSnapshot = job.update ? 'all' : (setup.updateSnapshot ??= config.snapshotOptions.updateSnapshot)
    setup.pattern ??= [config.testNamePattern]
    config.testNamePattern = job.pattern ? new RegExp(job.pattern) : setup.pattern[0]
    setup.locations ??= [config.includeTaskLocation]
    config.includeTaskLocation = job.lines.length > 0 || setup.locations[0]
    context.environment = { name: setup.environment, options: job.environment_options }
    const startedAt = performance.now()
    teardown = await vitestWorker.setupEnvironment(context)
    job.environmentTime = performance.now() - startedAt
    const { error } = await request({
      type: 'run',
      context: { files: [{ filepath: job.path, testLocations: job.lines.length > 0 ? job.lines : undefined }], providedContext: deserialize(Buffer.from(setup.provided, 'base64')), environment: context.environment, workerId: setup.worker, invalidates: [] },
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
    Object.defineProperty(globalThis, 'Request', originalRequest)
  } catch (error) {
    server.onUnhandledError(error)
  }
  restoreProcess(environmentVariables)
  restoreSettings()
  // What is still open can act on the next file. Closing takes a few turns.
  for (let turn = 0; turn < 3 && grew(resources); turn++) await new Promise(done => setImmediate(done))
  if (grew(resources)) dirty = true
  send({ type: 'done', memory: process.memoryUsage.rss(), dirty })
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
    if (job) job.cancelled = true
    toVitest({ t: 'q', m: 'onCancel', a: ['keyboard-input'] })
  },
  save_packages() {
    savePackages(setup.packages)
    send({ type: 'saved' })
  },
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

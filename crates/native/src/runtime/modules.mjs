// Runs the compiled files of the project, and puts mocks in the place of the real ones.
//
// The code comes from Rust in the form that Vite gives to its own runner: imports are calls of
// `__vite_ssr_import__`, and exports are getters on `__vite_ssr_exports__`.
import { AsyncLocalStorage } from 'node:async_hooks'
import { existsSync, readdirSync, statSync } from 'node:fs'
import { createRequire, isBuiltin } from 'node:module'
import { basename, dirname, extname, isAbsolute, join, resolve, sep } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import vm from 'node:vm'
import { automock } from './automock.mjs'
import { addMap } from './stacks.mjs'

const PARAMETERS = ['__vite_ssr_exports__', '__vite_ssr_import_meta__', '__vite_ssr_import__', '__vite_ssr_dynamic_import__', '__vite_ssr_exportAll__', '__vite_ssr_exportName__', '__filename', '__dirname', 'module', 'exports', 'require', 'babelHelpers']
// Strict, as every ES module.
const HEAD = `'use strict';async (${PARAMETERS.join(',')})=>{{`

/** Compiled decorators call these. */
const babelHelpers = {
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

let debugging = false
/** A debugger finds the source of a file only through a map inside of the code. */
export const keepMapsInCode = () => (debugging = true)

const compiled = new Map()
/** The function of a file. Test files that run in the same process share it. */
function compile({ id, code, sourceMap }) {
  const known = compiled.get(id)
  if (known?.code === code) return known.run
  const options = { filename: id, columnOffset: -HEAD.length, importModuleDynamically: vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER }
  // `#!` can only be the first thing of a file.
  const map = debugging && sourceMap ? `\n//# sourceMappingURL=data:application/json;base64,${Buffer.from(sourceMap).toString('base64')}` : ''
  const run = new vm.Script(`${HEAD}${code.replace(/^#!/, '//')}\n}}${map}`, options).runInThisContext()
  addMap(id, sourceMap)
  compiled.set(id, { code, run })
  return run
}
/** The ids of the files that ran, and where their code starts in what V8 sees. */
export const compiledFiles = () => new Map([...compiled.keys()].map(id => [id.split('?')[0], { startOffset: HEAD.length }]))

const isPrimitive = value => value === null || (typeof value !== 'object' && typeof value !== 'function')
const slashes = path => (sep === '/' ? path : path.split(sep).join('/'))

function exportAll(exports, from) {
  if (exports === from || isPrimitive(from) || Array.isArray(from) || from instanceof Promise) return
  for (const key in from) {
    if (key !== 'default' && key !== '__esModule' && !(key in exports)) Object.defineProperty(exports, key, { enumerable: true, configurable: true, get: () => from[key] })
  }
}

/** The same name for a module, however it was written: `node:fs`, `file:///x.js`, `/@fs/x.js`. */
export function toId(id) {
  if (id.startsWith('file:')) return slashes(fileURLToPath(id))
  id = id.replace(/^\/@fs\/(?=[A-Za-z]:)/, '').replace(/^\/@fs\//, '/')
  return id.startsWith('node:') && isBuiltin(id.slice(5)) ? id.slice(5) : id
}

/** `module`, `exports` and `require` for a file that mixes both kinds of modules. */
function commonJs(exports, url, interop) {
  let replaced = false
  let value
  const proxy = new Proxy(exports, {
    get: (target, key, receiver) => (Reflect.has(target, key) ? Reflect.get(target, key, receiver) : Object.prototype[key]),
    getPrototypeOf: () => Object.prototype,
    set(_, key, now) {
      // `exports.default = value` makes the value itself what CommonJS code would get.
      if (key === 'default' && interop && proxy !== now) {
        exportAll(proxy, now)
        exports.default = now
        return true
      }
      if (!Reflect.has(exports, 'default')) exports.default = {}
      const lost = replaced && isPrimitive(value)
      if (!lost && !isPrimitive(exports.default)) exports.default[key] = now
      if (lost || key !== 'default') Object.defineProperty(exports, key, { enumerable: true, configurable: true, get: () => (lost ? undefined : now) })
      return true
    },
  })
  const module = {
    get exports() {
      return proxy
    },
    set exports(now) {
      exportAll(proxy, now)
      exports.default = now
      value = now
      replaced = true
    },
  }
  return [module, proxy, createRequire(url)]
}

function importMeta(id, env) {
  const filename = id.split('?')[0]
  if (!isAbsolute(filename)) return { url: id, env }
  const url = pathToFileURL(filename).href
  return {
    url,
    filename: resolve(filename),
    dirname: dirname(resolve(filename)),
    main: false,
    env,
    resolve(specifier) {
      if (isBuiltin(specifier)) return specifier.startsWith('node:') ? specifier : `node:${specifier}`
      if (/^(\.{0,2}\/|[a-z]+:)/.test(specifier)) return new URL(specifier, url).href
      return pathToFileURL(createRequire(url).resolve(specifier)).href
    },
  }
}

// ---- `__mocks__` ---------------------------------------------------------------------------

function mockIn(folder, name) {
  if (!existsSync(folder)) return undefined
  for (const file of readdirSync(folder)) {
    if (basename(file, extname(file)) !== name) continue
    const path = join(folder, file)
    if (statSync(path).isFile()) return path
    const index = mockIn(path, 'index')
    if (index) return index
  }
}
const mockOf = (root, name) => mockIn(join(root, '__mocks__', dirname(name)), basename(name))

/** The file in a `__mocks__` folder that takes the place of a module. */
function findRedirect(root, { id, external, raw }) {
  if (external || isBuiltin(id) || !existsSync(id)) return mockOf(root, external ?? id)
  // The package of a workspace lies outside `node_modules`.
  const linked = /^[^./\0]/.test(raw) && !isAbsolute(raw) ? mockOf(root, raw) : undefined
  const path = join(dirname(id), '__mocks__', basename(id))
  return linked ?? (existsSync(path) ? path : undefined)
}

// ---- Modules -------------------------------------------------------------------------------

// Reading one of these must not say that the mock lacks an export.
const QUIET = ['__esModule', ...['asyncIterator', 'hasInstance', 'isConcatSpreadable', 'iterator', 'match', 'matchAll', 'replace', 'search', 'split', 'species', 'toPrimitive', 'toStringTag', 'unscopables'].map(name => Symbol[name])]

/** Says which export a mock lacks, instead of giving `undefined`. */
const guard = (exports, raw) =>
  new Proxy(exports, {
    get(target, key) {
      if (key === 'then') return target instanceof Promise ? target.then.bind(target) : undefined
      if (key in target || QUIET.includes(key)) return target[key]
      const error = new Error(
        `[vitest] No "${String(key)}" export is defined on the "${raw}" mock. Did you forget to return it from "vi.mock"?\nIf you need to partially mock a module, you can use "importOriginal" helper inside:\n`,
      )
      const codeFrame = `vi.mock(import("${raw}"), async (importOriginal) => {\n  const actual = await importOriginal()\n  return {\n    ...actual,\n    // your mocked methods\n  }\n})`
      throw Object.assign(error, { codeFrame })
    },
  })

export class Modules {
  nodes = new Map()
  /** Which module an address means. A bare name can mean another one in another file. */
  addresses = new Map()
  mocks = new Map()
  /** Calls of `vi.mock` that no import has seen yet. */
  queue = []
  /** Factories that run now, by the id of the mock, with everything that waits for them. */
  factories = new Map()
  running = new AsyncLocalStorage()
  watchers = new Set()

  /**
   * `fetch(url, importer)` gives the code of a file, or says that Node loads it. `external(id)`
   * loads such a one, and `own(url)` gives the modules that milon answers itself.
   */
  constructor({ fetch, resolve, external, own, root, env, isPackage, testFile, metaDefines = {}, interop = true }) {
    Object.assign(this, { fetch, find: resolve, external, own, root, env, isPackage, testFile, metaDefines, interop })
  }

  async nodeOf(url, importer) {
    const key = /^(\/|[A-Za-z]:|\0|node:|file:)/.test(url) ? url : `${importer ?? ''}\0${url}`
    const known = this.addresses.get(key)
    if (known?.meta) return known
    const own = this.own(url)
    const meta = own ? { own } : await this.fetchUnlessMocked(url, importer)
    const id = own ? url : toId(meta.externalize ?? meta.id)
    if (!this.nodes.has(id)) this.nodes.set(id, { id, importers: new Set() })
    const node = this.nodes.get(id)
    node.meta ??= meta
    this.addresses.set(key, node)
    return node
  }

  fetchUnlessMocked(url, importer) {
    if (/^(data|https?):/.test(url)) return { externalize: url }
    // A test can mock a package that is not installed.
    if (this.mocks.get(toId(url))?.missing) return { id: url, own: () => this.fetch(url, importer) }
    return this.fetch(url, importer)
  }

  async import(url) {
    return this.request(url)
  }

  async request(url, importer, stack = [], actual = false) {
    await this.register()
    const node = await this.nodeOf(url, importer?.id)
    if (importer) node.importers.add(importer.id)
    return this.enter(node, stack, actual)
  }

  async enter(node, stack, actual) {
    const mock = actual ? undefined : this.mocks.get(node.id)
    if (mock) {
      const exports = await this.enterMock(node, mock, stack)
      if (exports) return exports
    }
    if (node.done) return node.exports
    // In a circle nobody can wait, so the later one gets what is there already.
    if (node.exports && (stack.includes(node.id) || this.isCircular(node) || this.waitsFor(node.id))) return node.exports
    if (node.promise) return this.untilDone(node)
    node.promise = this.evaluate(node, [...stack, node.id])
    node.promise.then(
      () => (node.done = true),
      () => (node.failed = true),
    )
    return this.untilDone(node)
  }

  /** Whether the module is among those that led to it. */
  isCircular(node) {
    const seen = new Set()
    const visit = ids => {
      for (const id of ids) {
        if (id === node.id) return true
        if (seen.has(id)) continue
        seen.add(id)
        if (visit(this.nodes.get(id)?.importers ?? [])) return true
      }
      return false
    }
    return visit(node.importers)
  }

  async evaluate(node, stack) {
    const { meta, id } = node
    if (meta.own) return (node.exports = await meta.own())
    if (meta.externalize) return (node.exports = await this.external(meta.externalize))
    const exports = (node.exports = Object.create(null, { [Symbol.toStringTag]: { value: 'Module' } }))
    const run = compile(meta)
    const importing = importMeta(id, this.env)
    const file = id.split('?')[0]
    for (const [path, value] of Object.entries(this.metaDefines)) {
      const names = path.split('.')
      const last = names.pop()
      names.reduce((target, name) => (target[name] ||= {}), importing)[last] = value
    }
    // What Vite compiled starts by replacing it, and would miss what a test changes.
    const { env } = importing
    Object.defineProperty(importing, 'env', { get: () => env, set() {} })
    // Tests written next to the code ask for it.
    if (file === this.testFile) Object.defineProperty(importing, 'vitest', { get: () => this.own('vitest')() })
    const load = url => this.request(url, node, stack)
    const loadLater = async url => {
      url = String(url)
      return this.request(url.startsWith('file:') ? toId(url) : url, node, stack)
    }
    const define = (name, get) => Object.defineProperty(exports, name, { enumerable: true, configurable: true, get })
    const [module, moduleExports, require] = commonJs(exports, importing.url.startsWith('file:') ? importing.url : pathToFileURL(`${this.root}/x.js`).href, this.interop && !file.endsWith('.mjs'))
    await run(exports, importing, load, loadLater, from => exportAll(exports, from), define, importing.filename, importing.dirname, module, moduleExports, require, babelHelpers)
    return exports
  }

  // ---- Mocks -------------------------------------------------------------------------------

  /** What `vi.mock` said, until the next import. Finding a file takes time, and a call has none. */
  mock(raw, importer, factory) {
    const type = typeof factory === 'function' ? 'manual' : factory?.spy ? 'autospy' : 'automock'
    this.queue.push({ raw, importer, type, factory })
  }

  unmock(raw, importer) {
    this.queue.push({ raw, importer })
  }

  register() {
    if (this.queue.length === 0) return this.registering
    const calls = this.queue.splice(0)
    const before = this.registering
    const now = (async () => {
      await before
      const found = await Promise.all(calls.map(call => this.locate(call.raw, call.importer)))
      calls.forEach((call, index) => {
        const { id } = found[index]
        if (!call.type) return this.mocks.delete(id)
        const mock = { ...call, ...found[index] }
        const redirect = call.type === 'automock' ? findRedirect(this.root, mock) : undefined
        this.mocks.set(id, redirect ? { ...mock, type: 'redirect', redirect: slashes(redirect) } : mock)
      })
    })().finally(() => {
      if (this.registering === now) this.registering = undefined
    })
    this.registering = now
    return now
  }

  async locate(raw, importer) {
    const found = await this.find(raw, importer || undefined)
    if (!found) return { raw, id: toId(raw), url: raw, external: toId(raw), missing: true }
    const external = !isAbsolute(found.file) || this.isPackage(found.file) ? toId(raw) : undefined
    return { raw, id: toId(found.id), url: found.id, external }
  }

  async enterMock(node, mock, stack) {
    const key = `mock:${node.id}`
    const own = stack.includes(key) || stack.includes(node.id) || this.isRunning(key)
    if (mock.type === 'redirect') {
      return stack.includes(mock.redirect) ? undefined : this.enter(await this.nodeOf(mock.redirect), stack, true)
    }
    if (mock.exports) return mock.exports
    // A mock that asks for its own module gets the real one.
    if (own) return undefined
    return this.once(key, [...stack, key], () => this.build(node, mock, stack))
  }

  async build(node, mock, stack) {
    if (mock.type !== 'manual') {
      const actual = await this.enter(node, stack, true)
      return (mock.exports = automock(actual, { type: mock.type }))
    }
    const original = () => this.enter(node, this.running.getStore()?.at(-1)?.stack ?? stack, true)
    let exports
    try {
      exports = await mock.factory(original)
    } catch (cause) {
      throw new Error(
        '[vitest] There was an error when mocking a module. If you are using "vi.mock" factory, make sure there are no top level variables inside, since this call is hoisted to top of the file. Read more: https://vitest.dev/api/vi.html#vi-mock',
        { cause },
      )
    }
    if (exports === null || typeof exports !== 'object' || Array.isArray(exports)) {
      throw new TypeError(`[vitest] vi.mock("${mock.raw}", factory?: () => unknown) is not returning an object. Did you mean to return an object with a "default" key?`)
    }
    return (mock.exports = guard(exports, mock.raw))
  }

  /** The mocks whose factories led to the code that runs now. */
  current() {
    return (this.running.getStore() ?? []).map(it => it.key)
  }

  isRunning(key) {
    return this.factories.has(key) && (this.current().includes(key) || this.waitsFor(key))
  }

  /** Whether `id` waits for a factory that runs around this code, so waiting for it never ends. */
  waitsFor(id) {
    const seen = new Set(this.current())
    for (const key of seen) {
      const waiting = this.factories.get(key)?.waiting
      if (waiting?.has(id)) return true
      for (const other of waiting ?? []) if (this.factories.has(other)) seen.add(other)
    }
    return false
  }

  once(key, stack, run) {
    const around = this.running.getStore() ?? []
    const waiting = [...stack.filter(id => id !== key), ...around.map(it => it.key)]
    const pending = this.factories.get(key)
    if (pending) {
      for (const id of waiting) pending.waiting.add(id)
      for (const look of this.watchers) look()
      return pending.promise
    }
    const factory = { waiting: new Set(waiting) }
    this.factories.set(key, factory)
    factory.promise = this.running.run([...around, { key, stack }], run).finally(() => this.factories.delete(key))
    return factory.promise
  }

  /** Waits for a module, but not when it starts to wait for the factory that asks. */
  async untilDone(node) {
    if (this.current().length === 0) return node.promise
    let look
    const circle = new Promise(done => {
      look = () => this.waitsFor(node.id) && done(node.exports)
    })
    this.watchers.add(look)
    try {
      return await Promise.race([node.promise, circle])
    } finally {
      this.watchers.delete(look)
    }
  }

  async importActual(raw, importer) {
    const { url } = await this.locate(raw, importer)
    const stack = this.running.getStore()?.at(-1)?.stack ?? [importer]
    return this.enter(await this.nodeOf(url, importer), stack, true)
  }

  async importMock(raw, importer) {
    await this.register()
    const place = await this.locate(raw, importer)
    const node = await this.nodeOf(place.url, importer)
    const redirect = findRedirect(this.root, place)
    const mock = this.mocks.get(node.id) ?? (redirect ? { type: 'redirect', redirect: slashes(redirect) } : { type: 'automock' })
    if (mock.type === 'manual' || mock.type === 'redirect') return this.enterMock(node, mock, [importer])
    return automock(await this.enter(node, [importer], true), { type: mock.type })
  }

  // ---- `vi` --------------------------------------------------------------------------------

  /** `vi.resetModules`: every module runs again when it is imported the next time. */
  reset() {
    for (const node of this.nodes.values()) {
      if (node.meta.own) continue
      node.importers.clear()
      node.exports = node.promise = undefined
      node.done = node.failed = false
    }
  }

  /** The modules that still run. */
  unfinished() {
    return [...this.nodes.values()].filter(node => node.promise && !node.done && !node.failed).map(node => node.promise)
  }
}

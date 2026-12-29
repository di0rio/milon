// Collects the tests of one file and runs them: suites, hooks, retries, timeouts and `only`.
// What goes into and out of a test file belongs to `worker.mjs`, which gives it as `events`.
import { relative, sep } from 'node:path'
import { util } from './chai.mjs'
import { describeError, formatMessage, hooks as engine, inspect } from './expect.mjs'
import { cleanUp, cleanUpFrom, Fixtures, openFixtures, withFixtures } from './fixtures.mjs'

// Tests replace these.
const { setTimeout, clearTimeout } = globalThis
const now = performance.now.bind(performance)
const unixNow = Date.now

/** What runs now. A worker runs one file at a time. */
let config
let events
let file
let collector
/** Hooks only count until the first test starts. */
let collecting
let running
/** The test or suite whose code runs now, for the logs. */
let current
let slots
let testSlots
const tests = new Set()

export const getCurrentTest = () => running
export const getCurrentTask = () => current
export const getCurrentSuite = () => {
  if (!collector) throw new Error('Tests can only be defined in a test file that milon runs')
  return collector
}

const hooksOf = new WeakMap()
const bodies = new WeakMap()
export const getSuiteHooks = suite => hooksOf.get(suite)
export const getTestFn = test => bodies.get(test)
const noHooks = () => ({ beforeAll: [], afterAll: [], beforeEach: [], afterEach: [], aroundEach: [], aroundAll: [] })

// ---- Errors --------------------------------------------------------------------------------

class SkipError extends Error {
  code = 'VITEST_PENDING'
  constructor(note) {
    super('test is skipped; abort execution')
    this.note = note
  }
}
class AbortError extends Error {
  name = 'TestRunAbortError'
}
const named = (name, message) => Object.assign(new Error(message), { name })

/** Shows where the test or hook was written, because a timeout happens nowhere. */
function from(error, origin) {
  const stack = origin?.stack?.split('\n    at ').slice(1)
  if (stack) error.stack = [`${error.name}: ${error.message}`, ...stack].join('\n    at ')
  return error
}

const flat = error => (error instanceof AggregateError ? error.errors : [error])

function fail(result, thrown) {
  if (thrown instanceof SkipError) return Object.assign(result, { state: 'skip', note: thrown.note, pending: true })
  if (thrown instanceof AbortError) return Object.assign(result, { state: 'skip', note: thrown.message })
  result.state = 'fail'
  result.errors = [...(result.errors ?? []), ...(Array.isArray(thrown) ? thrown : [thrown]).flatMap(flat).map(error => describeError(error))]
}

// ---- Time ----------------------------------------------------------------------------------

/** Lets only some run at once. */
function limiter(most) {
  let busy = 0
  const waiting = []
  const release = () => {
    busy--
    waiting.shift()?.()
  }
  const acquire = async () => {
    if (busy >= most) await new Promise(done => waiting.push(done))
    busy++
    let released = false
    return () => {
      if (!released) release()
      released = true
    }
  }
  const limit = async run => {
    const done = await acquire()
    try {
      return await run()
    } finally {
      done()
    }
  }
  return Object.assign(limit, { acquire })
}

const isThenable = value => value !== null && typeof value === 'object' && typeof value.then === 'function'

function timeoutError(kind, limit, origin) {
  const [what, setting] = kind === 'hook' ? ['Hook', 'hookTimeout'] : ['Test', 'testTimeout']
  const message = `${what} timed out in ${limit}ms.\nIf this is a long-running ${what.toLowerCase()}, pass a timeout value as the last argument or configure it globally with "${setting}".`
  return from(named(kind === 'hook' ? 'HookTimeoutError' : 'TestTimeoutError', message), origin)
}

/** `late` hears of the error, to stop what still runs. */
function withTimeout(run, limit, kind, origin, late) {
  if (limit <= 0 || limit === Infinity) return run
  return (...args) =>
    new Promise((resolve, reject) => {
      const end = now() + limit
      const expire = () => {
        const error = timeoutError(kind, limit, origin)
        late?.(error, ...args)
        reject(error)
      }
      const timer = setTimeout(expire, limit)
      timer.unref?.()
      const finish = value => {
        clearTimeout(timer)
        // Code that never waits keeps the timer from running.
        if (now() >= end) expire()
        else resolve(value)
      }
      const refuse = error => {
        clearTimeout(timer)
        reject(error)
      }
      try {
        const value = run(...args)
        if (isThenable(value)) value.then(finish, refuse)
        else finish(value)
      } catch (error) {
        refuse(error)
      }
    })
}

const aborts = new WeakMap()
const abort = (context, error) => aborts.get(context)?.abort(error)
function renewSignal(context) {
  if (aborts.get(context)?.signal.reason instanceof AbortError) return
  const controller = new AbortController()
  aborts.set(context, controller)
  context.signal = controller.signal
}

/** Ends with the test's signal, also when the test itself never does. */
function untilAborted(run, context) {
  return (...args) =>
    new Promise((resolve, reject) => {
      const { signal } = context
      const stop = () => reject(signal.reason)
      signal.addEventListener('abort', stop, { once: true })
      try {
        const value = run(...args)
        if (!isThenable(value)) {
          signal.removeEventListener('abort', stop)
          return resolve(value)
        }
        value.then(resolve, reject).finally(() => signal.removeEventListener('abort', stop))
      } catch (error) {
        signal.removeEventListener('abort', stop)
        reject(error)
      }
    })
}

// ---- What a test gets ----------------------------------------------------------------------

function recordAsync(test, promise) {
  promise = promise.finally(() => {
    const index = test.promises?.indexOf(promise) ?? -1
    if (index >= 0) test.promises.splice(index, 1)
  })
  ;(test.promises ??= []).push(promise)
  return promise
}

export async function recordArtifact(test, artifact) {
  test.artifacts.push(artifact)
  return artifact
}

function createContext(test) {
  const context = () => {
    throw new Error('done() callback is deprecated, use promise instead')
  }
  renewSignal(context)
  context.task = test
  context.skip = (condition, note) => {
    if (condition === false) return
    test.result ??= { state: 'skip' }
    test.result.pending = true
    throw new SkipError(typeof condition === 'string' ? condition : note)
  }
  context.annotate = (message, type, attachment) => {
    if (test.result && test.result.state !== 'run') {
      throw new Error(`Cannot annotate tests outside of the test run. The test "${test.name}" finished running with the "${test.result.state}" state already.`)
    }
    const annotation = { message, type: typeof type === 'string' ? type : 'notice' }
    const attached = typeof type === 'object' ? type : attachment
    if (attached) annotation.attachment = attached
    const location = events.locate?.(new Error('annotation'))
    if (location) annotation.location = location
    test.annotations.push(annotation)
    return recordAsync(test, Promise.resolve(annotation))
  }
  context.onTestFailed = (...args) => addTestHook(test, 'onFailed', ...args)
  context.onTestFinished = (...args) => addTestHook(test, 'onFinished', ...args)
  events.extendContext?.(context, test)
  return context
}

function addTestHook(test, list, handler, timeout) {
  ;(test[list] ??= []).push(withTimeout(handler, timeout ?? config.hookTimeout, 'hook', new Error('hook'), error => abort(test.context, error)))
}

/** `onTestFailed` and `onTestFinished` as functions of the package. */
const testHook = (name, list) => (handler, timeout) => {
  if (!running) throw new Error(`Hook ${name}() can only be called inside a test`)
  addTestHook(running, list, handler, timeout)
}
export const onTestFailed = testHook('onTestFailed', 'onFailed')
export const onTestFinished = testHook('onTestFinished', 'onFinished')

// ---- Names ---------------------------------------------------------------------------------

const toName = name => (typeof name === 'string' ? name : typeof name === 'function' ? name.name || '<anonymous>' : String(name))
const join = (...names) => names.filter(name => name !== undefined).join(' > ')
const isObject = value => value !== null && typeof value === 'object' && !Array.isArray(value)

function valueAt(object, path) {
  let value = object
  for (const key of path.split('.')) {
    value = value === null || value === undefined ? undefined : Object(value)[key]
    if (value === undefined) return undefined
  }
  return value
}

const PLACEHOLDER = /%[sdjifoOc%]/g

/** Fills `%s`, `$name`, `$0` and `%#` in the name given to `each` and `for`. */
function toTitle(template, items, index) {
  if (/%[#$]/.test(template)) template = template.replace(/%%|%#|%\$/g, found => (found === '%#' ? index : found === '%$' ? index + 1 : found))
  const places = template.split('%').length - 1
  let floats = -1
  template = template.replace(/%f/g, found => (Object.is(items[++floats], -0) ? '-%f' : found))
  const options = { truncate: config.taskTitleValueFormatTruncate }
  const named = isObject(items[0])
  const attributes = text =>
    text.replace(config.major < 5 ? /\$([$\w.]+)/g : /\$([$\p{ID_Continue}.]+)/gu, (_, key) => {
      const position = /^\d+$/.test(key)
      if (!named && !position) return `$${key}`
      let value = named ? valueAt(items[0], key) : undefined
      if (value === undefined && position) value = items[key]
      // With quotes around text, before Vitest 5.
      if (config.major < 5) return util.objDisplay(value)
      if (typeof value === 'string') return options.truncate && value.length > options.truncate ? `${value.slice(0, options.truncate - 1)}…` : value
      return inspect(value, options)
    })
  let title = ''
  let last = 0
  let next = 0
  for (const { 0: found, index: at } of template.matchAll(PLACEHOLDER)) {
    title += attributes(template.slice(last, at))
    title += next < places ? formatMessage([found, items[next++]], options) : found
    last = at + found.length
  }
  return title + attributes(template.slice(last))
}

/** The rows of a tagged template: each.`a | b\n${1} | ${2}`. */
function toRows(strings, values) {
  const names = strings.join('').trim().replace(/ /g, '').split('\n')[0].split('|')
  const rows = []
  for (let at = 0; at + names.length <= values.length; at += names.length) rows.push(Object.fromEntries(names.map((name, index) => [name, values[at + index]])))
  return rows
}

// ---- Tags ----------------------------------------------------------------------------------

const list = value => (value === undefined || value === null ? [] : [value].flat())
const known = name => config.tags?.find(tag => tag.name === name)

function checkTags(tags) {
  if (!config.strictTags) return
  const strange = tags.find(tag => !known(tag))
  if (strange === undefined) return
  const names = (config.tags ?? []).map(tag => `- ${tag.name}${tag.description ? `: ${tag.description}` : ''}`)
  throw new Error(
    names.length === 0
      ? `The Vitest config doesn't define any "tags", cannot apply "${strange}" tag for this test. See: https://vitest.dev/guide/test-tags`
      : `The tag "${strange}" is not defined in the configuration. Available tags are:\n${names.join('\n')}`,
  )
}

/** `a and (b or not c*)`, also with `&&`, `||` and `!`. */
export function tagsFilter(expressions) {
  const filters = list(expressions).map(expression => {
    const words = expression.match(/\(|\)|&&|\|\||!|[^\s()!&|]+/g) ?? []
    let at = 0
    const is = (...names) => names.includes(words[at]?.toLowerCase()) && ++at
    const single = () => {
      if (is('not', '!')) {
        const inner = single()
        return tags => !inner(tags)
      }
      if (is('(')) {
        const inner = any()
        if (!is(')')) throw new Error(`Invalid tags expression: missing closing ")" in "${expression}"`)
        return inner
      }
      const word = words[at++]
      if (word === undefined) throw new Error(`Invalid tags expression: unexpected end of "${expression}"`)
      const pattern = new RegExp(`^${word.split('*').map(part => part.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*')}$`)
      return tags => tags.some(tag => pattern.test(tag))
    }
    const all = () => {
      const parts = [single()]
      while (is('and', '&&')) parts.push(single())
      return tags => parts.every(part => part(tags))
    }
    const any = () => {
      const parts = [all()]
      while (is('or', '||')) parts.push(all())
      return tags => parts.some(part => part(tags))
    }
    const filter = any()
    if (at < words.length) throw new Error(`Invalid tags expression: unexpected "${words[at]}" in "${expression}"`)
    return filter
  })
  return tags => filters.every(filter => filter(tags))
}

// ---- Collecting ----------------------------------------------------------------------------

const defined = object => Object.fromEntries(Object.entries(object ?? {}).filter(([, value]) => value !== undefined))

/** `(name, fn, timeout)`, `(name, options, fn)` or `(name, fn)`. */
function readArguments(second, third) {
  if (third !== null && typeof third === 'object') {
    throw new TypeError('Signature "test(name, fn, { ... })" was deprecated in Vitest 3 and removed in Vitest 4. Please, provide options as a second argument instead.')
  }
  if (typeof second === 'function' && typeof third === 'function') throw new TypeError('Cannot use two functions as arguments. Please use the second argument for options.')
  const options = typeof third === 'number' ? { timeout: third } : typeof second === 'object' && second !== null ? { ...second } : {}
  return { options, run: typeof second === 'function' ? second : typeof third === 'function' ? third : undefined }
}

const modeOf = ({ only, skip, todo }) => (only ? 'only' : skip ? 'skip' : todo ? 'todo' : 'run')

function addTest(name, options, run) {
  const parent = getCurrentSuite()
  if (running) throw new Error('Calling the test function inside another test function is not allowed. Please put it inside "describe" or "suite" so it can be properly collected.')
  const suite = parent.suite === file ? undefined : parent.suite
  const tags = [...new Set([...parent.suite.tags, ...list(options.tags)])]
  checkTags(tags)
  const byPriority = tags.map(known).filter(Boolean).sort((a, b) => (b.priority ?? Infinity) - (a.priority ?? Infinity))
  const fromTags = Object.assign({}, ...byPriority.map(({ name, description, priority, meta, ...rest }) => defined(rest)))
  const { fixtures } = options
  const own = options.meta
  options = { ...parent.options, ...fromTags, ...defined(options) }
  const test = {
    id: '',
    name,
    fullName: join(suite?.fullName ?? file.fullName, name),
    fullTestName: join(suite?.fullTestName, name),
    suite,
    each: options.each,
    fails: options.fails,
    type: 'test',
    file,
    timeout: options.timeout ?? config.testTimeout,
    retry: options.retry ?? config.retry,
    repeats: options.repeats ?? config.repeats,
    mode: modeOf(options),
    meta: Object.assign(Object.create(null), ...byPriority.map(tag => tag.meta), suite?.meta, own),
    annotations: [],
    artifacts: [],
    benchmarks: [],
    tags,
  }
  if (test.mode === 'run' && !run) test.mode = 'todo'
  // `sequential` of Vitest 4 is only against the config, and never against a suite.
  const alone = config.major < 5 && options.sequential
  if (options.concurrent ?? (!alone && config.sequence.concurrent)) test.concurrent = true
  test.shuffle = parent.options.shuffle
  const context = createContext(test)
  Object.defineProperty(test, 'context', { value: context, enumerable: false })
  openFixtures(context, fixtures)
  const origin = new Error('test')
  if (config.includeTaskLocation) test.location = events.locate?.(origin)
  if (run) {
    const body = withFixtures(run, { context, suite: parent.suite })
    const settled = async () => {
      const value = await body()
      const errors = (await Promise.allSettled(test.promises ?? [])).filter(it => it.status === 'rejected').map(it => it.reason)
      if (errors.length > 0) throw errors
      return value
    }
    bodies.set(test, withTimeout(untilAborted(settled, context), test.timeout, 'test', origin, error => abort(context, error)))
  }
  parent.tasks.push(test)
  return test
}

const mixesAnew = () => {
  const [major, minor] = config.version.split('.').map(Number)
  return major > 5 || (major === 5 && minor >= 2)
}

function addSuite(name, options, factory, context) {
  if (running) throw new Error('Calling the suite function inside test function is not allowed. It can be only called at the top level or inside another suite function.')
  const parent = getCurrentSuite()
  const { meta: inherited, ...rest } = parent.options
  if (config.major < 5 && options.sequential) options.concurrent = false
  options = { ...rest, ...defined(options), ...defined({ shuffle: context.shuffle, concurrent: context.concurrent }) }
  options.shuffle ??= config.sequence.shuffle
  // `probe.mjs` knows only the config.
  if (options.shuffle && mixesAnew()) engine.unfit('random order of Vitest 5.2 and newer')
  let mode = (context.only ?? options.only) ? 'only' : (context.skip ?? options.skip) ? 'skip' : (context.todo ?? options.todo) ? 'todo' : 'run'
  if (mode === 'run' && !factory) mode = 'todo'
  if (inherited) options.meta = Object.assign(Object.create(null), inherited, options.meta)
  const above = parent.suite === file ? undefined : parent.suite
  checkTags(list(options.tags))
  const suite = {
    id: '',
    type: 'suite',
    name,
    fullName: join(above?.fullName ?? file.fullName, name),
    fullTestName: join(above?.fullTestName, name),
    suite: above,
    mode,
    each: context.each,
    file,
    shuffle: options.shuffle,
    tasks: [],
    meta: options.meta ?? Object.create(null),
    concurrent: options.concurrent,
    tags: [...new Set([...parent.suite.tags, ...list(options.tags)])],
  }
  if (config.includeTaskLocation) suite.location = events.locate?.(new Error('suite'))
  hooksOf.set(suite, noHooks())
  parent.tasks.push({ suite, options, tasks: suite.tasks, factory })
}

/** Runs the functions given to `describe`, after the code around them, as they nest. */
async function open(parent) {
  const before = collector
  collector = parent
  await parent.factory?.(api.test)
  collector = before
  for (const [index, child] of parent.tasks.entries()) {
    if (!('factory' in child)) continue
    await open(child)
    parent.suite.tasks[index] = child.suite
  }
  const { suite } = parent
  suite.containsOnly = suite.tasks.some(task => task.mode === 'only' || task.containsOnly)
  suite.containsTest = suite.tasks.some(task => task.type === 'test' || task.containsTest)
}

// ---- `it`, `describe` and hooks ------------------------------------------------------------

/** `it.skip.concurrent`: each word gives a function with one more setting. */
function chain(words, call, members, context = {}) {
  const it = (...args) => call(context, ...args)
  const add = extra => chain(words, call, members, { ...context, ...extra })
  Object.assign(it, members(context, add, it))
  for (const word of words) Object.defineProperty(it, word, { get: () => add({ [word]: true }) })
  Object.defineProperty(it, 'sequential', { get: () => (config.major < 5 ? add({ concurrent: false }) : undefined) })
  return it
}

/** `each` spreads a row that is a list, and `for` never does. */
function rows(add, cases, values, spread) {
  if (Array.isArray(cases) && values.length > 0) cases = toRows(cases, values)
  return (name, second, third) => {
    const { options, run } = readArguments(second, third)
    const lists = spread && cases.every(Array.isArray)
    cases.forEach((item, index) => {
      const title = toTitle(toName(name), Array.isArray(item) ? item : [item], index)
      add(title, options, run, lists ? item : [item])
    })
  }
}

function createTest(fixtures) {
  const call = ({ fixtures, ...context }, name, second, third) => {
    const { options, run } = readArguments(second, third)
    const concurrent = context.concurrent ?? options.concurrent
    addTest(toName(name), { ...context, ...defined(options), ...defined({ concurrent }), fixtures }, run)
  }
  const members = (context, extend, it) => {
    const add = (title, options, run) => addTest(title, { ...context, ...defined(options) }, run)
    const suiteHooks = Object.fromEntries(Object.entries(hooks).map(([name, hook]) => [name, (run, timeout) => hook(run, timeout, context.fixtures)]))
    return {
      each: (cases, ...values) => rows((title, options, run, args) => add(title, { ...options, each: true }, run && (() => run(...args))), cases, values, true),
      for: (cases, ...values) =>
        rows((title, options, run, [item]) => add(title, options, run && Object.assign(context => run(item, context), { fixturesOf: run, position: 1 })), cases, values, false),
      skipIf: condition => extend({ skip: Boolean(condition) }),
      runIf: condition => extend({ skip: !condition }),
      extend: (...args) => createTest(context.fixtures.extend(getScope(), ...args)),
      override: (...args) => {
        context.fixtures.override(getScope(), ...args)
        return it
      },
      scoped: (...args) => {
        console.warn('test.scoped() is deprecated and will be removed in future versions. Please use test.override() instead.')
        return it.override(...args)
      },
      describe: api.describe,
      suite: api.describe,
      ...suiteHooks,
      fn: call,
    }
  }
  return chain(['concurrent', 'skip', 'only', 'todo', 'fails'], call, members, { fixtures })
}

const getScope = () => ({ suite: collector?.suite, isTop: !collector || collector.suite === file, inject: name => events?.inject?.(name) })

function createDescribe() {
  const call = (context, name, second, third) => {
    const { options, run } = readArguments(second, third)
    addSuite(toName(name), options, run, context)
  }
  const members = (context, extend) => {
    const make = (each, spread) => (cases, ...values) =>
      rows((title, options, run, args) => addSuite(title, options, run && (() => run(...args)), { ...context, each }), cases, values, spread)
    return {
      each: make(true, true),
      for: make(undefined, false),
      skipIf: condition => (condition ? extend({ skip: true }) : api.describe),
      runIf: condition => (condition ? api.describe : extend({ skip: true })),
      fn: call,
    }
  }
  return chain(['concurrent', 'shuffle', 'skip', 'only', 'todo'], call, members)
}

function checkCallback(run, name) {
  if (typeof run === 'function') return
  const type = run === null ? 'Null' : run === undefined ? 'Undefined' : Object.prototype.toString.call(run).slice(8, -1)
  throw new TypeError(`"${name}" callback value must be Function, received "${type}"`)
}

const limits = new WeakMap()
const suiteHook = name => (run, timeout, fixtures) => {
  checkCallback(run, name)
  if (!collecting) return
  const origin = new Error('hook')
  const limit = timeout ?? config?.hookTimeout
  const { suite } = getCurrentSuite()
  const each = name.endsWith('Each')
  const around = name.startsWith('around')
  const options = each ? { suite } : { suite, fixtures, suiteHook: name, origin }
  const call = (context, inner) => {
    const body = around ? it => run(inner, it, suite) : it => run(it, suite)
    return withFixtures(Object.assign(body, { fixturesOf: run, position: around ? 1 : 0 }), options)(context)
  }
  // The two halves of an `around` hook have a limit each, see `callAround`.
  const hook = around ? call : withTimeout(call, limit, 'hook', origin, (error, context) => each && abort(context, error))
  limits.set(hook, { limit, origin })
  hooksOf.get(suite)[name].push(hook)
}
const hooks = Object.fromEntries(['beforeAll', 'afterAll', 'beforeEach', 'afterEach', 'aroundEach', 'aroundAll'].map(name => [name, suiteHook(name)]))

export const api = {}
api.describe = api.suite = createDescribe()
api.test = api.it = createTest(new Fixtures())
for (const [name, hook] of Object.entries(hooks)) api[name] = (run, timeout) => hook(run, timeout)

// ---- What runs -----------------------------------------------------------------------------

const MODES = ['run', 'queued']
const runs = task => MODES.includes(task.mode)

function setAll(suite, mode) {
  for (const task of suite.tasks) {
    if (!runs(task)) continue
    task.mode = mode
    if (task.type === 'suite') setAll(task, mode)
  }
}

function allowOnly(task) {
  if (config.allowOnly) return
  const error = new Error('[Vitest] Unexpected .only modifier. Remove it or pass --allowOnly argument to bypass this error')
  task.result = { state: 'fail', errors: [error] }
}

/** What the name pattern has to match. */
const nameFor = task => (config.major < 5 ? `${task.suite ? `${nameFor(task.suite)} ` : ''}${task.name}` : task.fullTestName)

/** Applies `only`, the name pattern, the lines and the tags. */
function chooseTasks({ pattern, lines, filter }) {
  const wanted = lines?.length > 0 ? new Set(lines) : undefined
  const found = new Set()
  const visit = (suite, isOnly, inLine) => {
    const someOnly = file.containsOnly && suite.containsOnly
    for (const task of suite.tasks) {
      const included = someOnly ? task.mode === 'only' || Boolean(task.containsOnly) : isOnly || task.mode === 'only'
      if (file.containsOnly) {
        if (task.mode === 'only') {
          allowOnly(task)
          task.mode = 'run'
        } else if (task.mode === 'run' && !included) task.mode = 'skip'
      }
      let matched = inLine
      if (wanted) {
        if (task.location && wanted.has(task.location.line)) {
          task.mode = 'run'
          found.add(task.location.line)
          matched = true
        } else if (inLine) task.mode = 'run'
        else if (task.type === 'test') task.mode = 'skip'
      }
      if (task.type === 'test') {
        if (pattern && !nameFor(task).match(pattern)) task.mode = 'skip'
        if (filter && !filter(task.tags)) task.mode = 'skip'
      } else if (task.mode === 'skip' || task.mode === 'todo') setAll(task, task.mode)
      else visit(task, included, matched)
    }
    if (runs(suite) && suite.tasks.length > 0 && !suite.tasks.some(runs)) suite.mode = 'skip'
  }
  visit(file, false, false)
  const missing = (lines ?? []).filter(line => !found.has(line))
  if (missing.length === 0) return
  const error = new Error(`No test found in ${file.name} in ${missing.length === 1 ? `line ${missing[0]}` : `lines ${missing.join(', ')}`}`)
  file.result = { ...file.result, state: 'fail', errors: [...(file.result?.errors ?? []), error] }
}

function number(suite) {
  suite.tasks.forEach((task, index) => {
    task.id = `${suite.id}_${index}`
    if (task.type === 'suite') number(task)
  })
}

/** The same ids as Vitest, which reports and editors keep. */
function hash(text) {
  let value = 0
  for (let index = 0; index < text.length; index++) value = ((value << 5) - value + text.charCodeAt(index)) | 0
  return String(value)
}

/** Mixes in an order that only the seed decides, the same as Vitest. */
export function shuffle(items, seed) {
  const random = () => {
    const x = Math.sin(seed++) * 10000
    return x - Math.floor(x)
  }
  const mixed = [...items]
  for (let left = mixed.length; left; ) {
    const index = Math.floor(random() * left--)
    ;[mixed[left], mixed[index]] = [mixed[index], mixed[left]]
  }
  return mixed
}

// ---- Running -------------------------------------------------------------------------------

/** `stack` runs what ends something in the opposite order. */
const ordered = (list, name) => (config.sequence.hooks === 'stack' && name.startsWith('after') ? [...list].reverse() : list)

async function inOrder(calls, name) {
  if (config.sequence.hooks !== 'parallel') {
    const values = []
    for (const call of calls) values.push(await slots(call))
    return values
  }
  const results = await Promise.allSettled(calls.map(call => slots(call)))
  const errors = [...new Set(results.filter(it => it.status === 'rejected').map(it => it.reason))]
  if (errors.length === 1) throw errors[0]
  if (errors.length > 1) throw new AggregateError(errors, `Multiple "${name}" hooks failed.`)
  return results.map(it => it.value)
}

/** Runs the hooks of the suite, and for each test also those of the suites around it. */
async function callHooks(suite, name, value, cleanups = []) {
  const parent = suite === file ? undefined : (suite.suite ?? file)
  if (name === 'beforeEach' && parent) await callHooks(parent, name, value, cleanups)
  const own = ordered(hooksOf.get(suite)[name], name)
  const calls = own.map(hook => async () => {
    const cleanup = await hook(value, suite)
    if (typeof cleanup !== 'function' || !name.startsWith('before')) return
    const { limit, origin } = limits.get(hook)
    cleanups.push(withTimeout(cleanup, limit, 'hook', origin, error => name === 'beforeEach' && abort(value, error)))
  })
  await inOrder(calls, name)
  if (name === 'afterEach' && parent) await callHooks(parent, name, value)
}

async function callCleanups(cleanups) {
  const order = config.sequence.hooks === 'stack' ? [...cleanups].reverse() : cleanups
  if (config.sequence.hooks === 'parallel') await Promise.all(order.map(cleanup => slots(cleanup)))
  else for (const cleanup of order) await slots(cleanup)
}

const aroundEachOf = suite => [...(suite === file ? [] : aroundEachOf(suite.suite ?? file)), ...hooksOf.get(suite).aroundEach]

/** Each hook wraps the next one, and calls it with `runTest()` or `runSuite()`. */
async function callAround(around, name, inner, value, late) {
  const callback = name === 'aroundEach' ? 'runTest()' : 'runSuite()'
  const errors = []
  const run = async index => {
    if (index === around.length) return inner()
    const { limit, origin } = limits.get(around[index])
    const watch = phase => {
      let timer
      const expired = new Promise((_, reject) => {
        if (limit <= 0 || limit === Infinity) return
        timer = setTimeout(() => {
          watching.over = true
          const error = from(named(`AroundHook${phase === 'setup' ? 'Setup' : 'Teardown'}Error`, `The ${phase} phase of "${name}" hook timed out after ${limit}ms.`), origin)
          late?.(error)
          reject(error)
        }, limit)
        timer.unref?.()
      })
      expired.catch(() => {})
      const watching = { expired, stop: () => clearTimeout(timer), over: false }
      return watching
    }
    let release = await slots.acquire()
    const setup = watch('setup')
    let teardown
    let inside
    const reached = Promise.withResolvers()
    const returned = Promise.withResolvers()
    const goInside = async () => {
      reached.resolve()
      setup.stop()
      release()
      await run(index + 1).catch(error => errors.push(error))
      release = await slots.acquire()
      teardown = watch('teardown')
      returned.resolve()
    }
    const next = async () => {
      if (setup.over) throw new Error('The hook already timed out')
      if (inside) throw named('AroundHookMultipleCallsError', `The \`${callback}\` callback was called multiple times in the \`${name}\` hook. The callback can only be called once per hook.`)
      await (inside = goInside())
    }
    const complete = (async () => {
      await around[index](value, next)
      if (!inside) {
        throw named('AroundHookSetupError', `The \`${callback}\` callback was not called in the \`${name}\` hook. Make sure to call \`${callback}\` to run the ${name === 'aroundEach' ? 'test' : 'suite'}.`)
      }
    })()
    complete.catch(() => {})
    try {
      await Promise.race([reached.promise, complete, setup.expired])
      await Promise.race([returned.promise, complete])
      await Promise.race([complete, ...(teardown ? [teardown.expired] : [])])
    } finally {
      release()
      setup.stop()
      // A hook can return without waiting for the test. The test still needs its own result.
      await inside
      release()
      teardown?.stop()
    }
  }
  await run(0).catch(error => errors.push(error))
  if (errors.length > 0) throw errors.flat()
}

const retryOf = retry => (typeof retry === 'object' && retry !== null ? retry : { count: retry })

function wantsRetry({ condition }, errors) {
  const error = errors?.at(-1)
  if (!error) return false
  if (!condition) return true
  return condition instanceof RegExp ? condition.test(error.message ?? '') : condition(error)
}

/** One attempt: hooks, the test, and everything that has to end after it. */
async function attempt(test, retry, repeat) {
  const { context, result } = test
  const suite = test.suite ?? file
  const guard = async run => {
    try {
      await run()
    } catch (error) {
      fail(result, error)
    }
  }
  const inner = async () => {
    const mark = cleanUpFrom.mark(context)
    const cleanups = []
    await guard(async () => {
      await events.beforeTry?.(test)
      result.repeatCount = repeat
      await callHooks(suite, 'beforeEach', context, cleanups)
      await slots(() => bodies.get(test)())
      await events.afterTry?.(test)
      if (result.state !== 'fail') result.state = 'pass'
    })
    await guard(async () => {
      await callHooks(suite, 'afterEach', context)
      await callCleanups(cleanups)
      await cleanUpFrom(context, mark)
    })
    const after = async (hooks, order) => {
      const { onTestFailed, onTestFinished } = context
      for (const name of ['onTestFailed', 'onTestFinished']) {
        context[name] = () => {
          throw new Error(`Cannot call "${name}" inside a test hook.`)
        }
      }
      if (order === 'stack') hooks = [...hooks].reverse()
      if (order === 'parallel') await Promise.all(hooks.map(hook => guard(() => slots(() => hook(context)))))
      else for (const hook of hooks) await guard(() => slots(() => hook(context)))
      Object.assign(context, { onTestFailed, onTestFinished })
    }
    await after(test.onFinished ?? [], 'stack')
    if (result.state === 'fail') await after(test.onFailed ?? [], config.sequence.hooks)
    test.onFailed = test.onFinished = undefined
  }
  const around = aroundEachOf(suite)
  if (around.length === 0) await inner()
  else await callAround(around, 'aroundEach', inner, context, error => abort(context, error)).catch(error => fail(result, error))
  await guard(() => cleanUp(context))
}

const suiteOf = task => task.suite ?? file

async function runTest(test) {
  if (events.cancelled?.()) test.mode = 'skip'
  if (!runs(test) || test.result?.state === 'fail') return events.finished(test)
  const start = now()
  const result = (test.result = { state: 'run', startTime: unixNow(), retryCount: 0, attempts: [] })
  tests.add(test)
  running = current = test
  events.started?.(test)
  const retry = retryOf(test.retry)
  const old = config.major < 5
  let failed = false
  for (let repeat = 0; repeat <= (test.repeats ?? 0) && result.state !== 'skip'; repeat++) {
    if (!old) result.state = 'run'
    for (let again = 0; again <= (retry.count ?? 0); again++) {
      if (!old && (again > 0 || repeat > 0)) renewSignal(test.context)
      const before = result.errors?.length ?? 0
      const began = now()
      await attempt(test, again, repeat)
      if (result.pending || result.state === 'skip') {
        test.mode = 'skip'
        result.state = 'skip'
        delete result.errors
        break
      }
      const errors = () => result.errors?.slice(before) ?? []
      if (test.fails && !old) {
        if (result.state === 'pass') fail(result, new Error('Expect test to fail'))
        else if (!errors().some(error => error.__vitest_test_syntax_error__)) {
          result.state = 'pass'
          result.errors.length = before
          if (before === 0) delete result.errors
        }
      }
      result.attempts.push({ state: result.state, errors: errors().length > 0 ? errors() : undefined, duration: now() - began, retryIndex: again, repeatIndex: repeat })
      if (result.state === 'pass' || again === (retry.count ?? 0) || !wantsRetry(retry, result.errors)) break
      result.state = 'run'
      result.retryCount++
      if (retry.delay > 0) await new Promise(done => setTimeout(done, retry.delay))
    }
    failed ||= result.state === 'fail'
  }
  if (failed && !old) result.state = 'fail'
  // Vitest 4 looks at `fails` once, after every retry and repeat.
  if (test.fails && old && result.state !== 'skip') {
    const passed = result.state === 'pass'
    delete result.errors
    if (passed) fail(result, new Error('Expect test to fail'))
    else result.state = 'pass'
  }
  tests.delete(test)
  running = undefined
  current = suiteOf(test)
  result.duration = now() - start
  await events.finished(test)
}

function skipAll(suite) {
  for (const task of suite.tasks) {
    task.mode = 'skip'
    task.result = { ...task.result, state: 'skip' }
    if (task.type === 'suite') skipAll(task)
    else events.finished(task)
  }
}

/** Neighbours that are concurrent run together, and the others one by one. */
function groups(suite) {
  const all = []
  for (const task of suite.tasks) {
    if (all.length > 0 && all.at(-1)[0].concurrent === task.concurrent) all.at(-1).push(task)
    else all.push([task])
  }
  return all
}

const runTask = task => (task.type === 'test' ? testSlots(() => runTest(task)) : runSuite(task))

async function runChildren(suite) {
  for (let group of groups(suite)) {
    if (group[0].concurrent) {
      const limit = limiter(config.maxConcurrency)
      await Promise.all(group.map(task => limit(() => runTask(task))))
      continue
    }
    if (suite.shuffle) {
      const { seed } = config.sequence
      const kinds = [group.filter(task => task.type === 'suite'), group.filter(task => task.type === 'test')]
      group = shuffle(kinds, seed).flatMap(kind => shuffle(kind, seed))
    }
    for (const task of group) await runTask(task)
  }
}

const hasFailed = suite => suite.tasks.some(task => task.result?.state === 'fail' || (task.type === 'suite' && hasFailed(task)))

async function runSuite(suite) {
  if (events.cancelled?.()) suite.mode = 'skip'
  if (suite.result?.state === 'fail') return skipAll(suite)
  if (!runs(suite)) {
    suite.result = { state: suite.mode, startTime: unixNow() }
    return
  }
  const start = now()
  const result = (suite.result = { state: 'run', startTime: unixNow() })
  current = suite
  let started = false
  const inner = async () => {
    started = true
    const cleanups = []
    try {
      try {
        await callHooks(suite, 'beforeAll', suite, cleanups)
      } catch (error) {
        fail(result, error)
        skipAll(suite)
        return
      }
      await runChildren(suite)
    } finally {
      try {
        await callHooks(suite, 'afterAll', suite)
        await callCleanups(cleanups)
        if (suite === file) await Fixtures.cleanUpFile(file)
      } catch (error) {
        fail(result, error)
      }
    }
  }
  try {
    const { aroundAll } = hooksOf.get(suite)
    if (aroundAll.length === 0) await inner()
    else await callAround(aroundAll, 'aroundAll', inner, suite)
  } catch (error) {
    if (!started) skipAll(suite)
    fail(result, error)
  }
  if (!config.passWithNoTests && !suite.containsTest) {
    result.state = 'fail'
    if (!result.errors?.length) result.errors = [new Error(`No test found in suite ${suite.name}`)]
  } else result.state = result.errors?.length || hasFailed(suite) ? 'fail' : 'pass'
  result.duration = now() - start
  current = suiteOf(suite)
}

/** Ends what runs now, as when the user stops the run. */
export function cancel() {
  const error = new AbortError('The test run was aborted by the user.')
  for (const test of tests) abort(test.context, error)
}

/**
 * Runs one test file. `events.load(path, kind)` runs a setup file or the test file, and
 * `events` hears of the file, of each test, and says what only the worker knows.
 */
export async function runFile({ path, tags = [], lines, pattern, config: settings, events: worker }) {
  config = settings
  events = worker
  slots = limiter(config.maxConcurrency)
  testSlots = limiter(config.maxConcurrency)
  running = undefined
  tests.clear()
  const name = relative(config.root, path).split(sep).join('/')
  file = {
    id: hash(config.major < 5 ? name + (config.name || '') : [name, config.name || '', '', ''].join('\0')),
    name,
    fullName: name,
    type: 'suite',
    mode: 'run',
    filepath: path,
    tasks: [],
    meta: Object.create(null),
    projectName: config.name,
    pool: config.pool,
    shuffle: config.sequence.shuffle,
    tags,
    setupDuration: 0,
  }
  Object.defineProperty(file, 'file', { value: file, enumerable: false })
  current = file
  hooksOf.set(file, noHooks())
  events.opened?.(file)
  collector = { suite: file, options: {}, tasks: [] }
  collecting = true
  const top = collector
  try {
    checkTags(tags)
    const setup = now()
    const files = list(config.setupFiles)
    if (config.sequence.setupFiles === 'parallel') await Promise.all(files.map(it => events.load(it, 'setup')))
    else for (const it of files) await events.load(it, 'setup')
    const start = now()
    if (files.length > 0) file.setupDuration = start - setup
    await events.load(path, 'test')
    file.tasks = top.tasks.slice()
    await open({ ...top, tasks: file.tasks, factory: undefined })
    file.collectDuration = now() - start
  } catch (error) {
    file.tasks = []
    file.result = { state: 'fail', errors: flat(error).map(error => describeError(error)) }
  }
  collecting = false
  number(file)
  file.containsOnly = file.tasks.some(task => task.mode === 'only' || task.containsOnly)
  file.containsTest = file.tasks.some(task => task.type === 'test' || task.containsTest)
  chooseTasks({ pattern, lines, filter: config.tagsFilter && tagsFilter(config.tagsFilter) })
  await events.collected?.(file)
  if (file.tasks.length === 0 && !config.passWithNoTests && !file.result?.errors?.length) {
    file.result = { state: 'fail', errors: [new Error(`No test suite found in file ${file.filepath}`)] }
  }
  // A file that never started says nothing about which of its snapshots are still in use.
  file.started = file.result?.state !== 'fail'
  await runSuite(file)
  await Fixtures.cleanUpWorker()
  collector = undefined
  return file
}

// `vi`: mocks, fake timers, and everything else that a test can change around itself.
import { automock } from './automock.mjs'
import { hooks } from './expect.mjs'
import { clearAllMocks, fn, isMockFunction, isWhenChain, resetAllMocks, restoreAllMocks, spyOn, when } from './spy.mjs'
import { callSites } from './stacks.mjs'
import { FakeTimers } from './timers.mjs'

// Tests replace these.
const { setTimeout, setInterval, clearTimeout, clearInterval } = globalThis

let modules
let config
let configBefore
let env
let timers
const globals = new Map()
const variables = new Map()

/** Everything that `vi` works on belongs to one test file. */
export function connect(file) {
  ;({ modules, config, env } = file)
  configBefore = undefined
  timers = new FakeTimers({ global: globalThis, config: config.fakeTimers, childProcess: config.pool !== 'threads' })
}

/** The file of the project that called `vi`. Mocks are relative to it. */
function caller() {
  const files = callSites(15).map(site => site.getFileName())
  // The first ones are this file, and what is between them and the project is a package.
  const own = files.findLastIndex((file, index) => file === import.meta.url && files.slice(0, index).every(it => it === file || it?.endsWith('/stacks.mjs')))
  const file = files[own + 1]
  return file ? file.replace(/^file:\/\/\/(?=[A-Za-z]:)/, '').replace(/^file:\/\//, '') : ''
}

function checkPath(name, path) {
  if (typeof path !== 'string') throw new TypeError(`vi.${name}() expects a string path, but received a ${typeof path}`)
}

function mock(name, path, factory) {
  checkPath(name, path)
  modules.mock(path, caller(), factory)
}

/** Copies where an error started to one that was made somewhere else. */
function moveTo(error, origin) {
  if (error.stack !== undefined) error.stack = origin.stack.replace(origin.message, () => error.message)
  return error
}

function withPrefix(error, prefix) {
  try {
    if (prefix && typeof error?.message === 'string' && !error.message.startsWith(`${prefix}: `)) error.message = `${prefix}: ${error.message}`
  } catch {
    // Some errors cannot change.
  }
  return error
}

/** Calls `check` again and again. It ends the wait with `finish`, or remembers an error. */
function wait(callback, options, name, isDone, failsAtOnce) {
  const { interval = 50, timeout = 1000, message } = typeof options === 'number' ? { timeout: options } : (options ?? {})
  const origin = new Error('STACK_TRACE_ERROR')
  return new Promise((resolve, reject) => {
    let pending = false
    let last
    let over = false
    let timer
    let repeat
    const end = (settle, value) => {
      if (over) return
      over = true
      clearTimeout(timer)
      clearInterval(repeat)
      settle(value)
    }
    const fail = error => {
      if (failsAtOnce) end(reject, withPrefix(error, message))
      else last = { error }
    }
    const take = value => isDone(value) && end(resolve, value)
    const check = () => {
      if (timers.isFakeTimers()) timers.advanceTimersByTime(interval)
      if (pending) return
      try {
        const value = callback()
        if (value === null || typeof value !== 'object' || typeof value.then !== 'function') return take(value)
        pending = true
        value.then(
          value => {
            pending = false
            take(value)
          },
          error => {
            pending = false
            fail(error)
          },
        )
      } catch (error) {
        fail(error)
      }
    }
    check()
    if (over) return
    timer = setTimeout(() => end(reject, withPrefix(last?.error || moveTo(new Error(`Timed out in ${name}!`), origin), message)), timeout)
    repeat = setInterval(check, interval)
  })
}

/** Waits until no `import()` runs any more. */
async function dynamicImportSettled() {
  await new Promise(done => setTimeout(done, 0))
  const running = modules.unfinished()
  if (running.length === 0) return
  await Promise.allSettled(running)
  await dynamicImportSettled()
}

const chained = {}
for (const name of ['runOnlyPendingTimers', 'runAllTimers', 'runAllTicks', 'advanceTimersByTime', 'advanceTimersToNextTimer', 'advanceTimersToNextFrame', 'setSystemTime', 'clearAllTimers', 'setTimerTickMode', 'useRealTimers']) {
  chained[name] = (...args) => {
    // Vitest ignores the number of steps.
    timers[name](...(name === 'advanceTimersToNextTimer' ? [] : args))
    return vi
  }
}
for (const name of ['runOnlyPendingTimersAsync', 'runAllTimersAsync', 'advanceTimersByTimeAsync', 'advanceTimersToNextTimerAsync']) {
  chained[name] = async (...args) => {
    await timers[name](...(name === 'advanceTimersToNextTimerAsync' ? [] : args))
    return vi
  }
}
for (const [name, run] of Object.entries({ clearAllMocks, resetAllMocks, restoreAllMocks })) {
  chained[name] = () => {
    run()
    return vi
  }
}

export const vi = {
  ...chained,
  useFakeTimers(options) {
    const all = { ...config.fakeTimers, ...options }
    // Vitest 4 does not know this option.
    if (config.major < 5) delete all.toNotFake
    timers.configure(all)
    timers.useFakeTimers()
    return vi
  },
  isFakeTimers: () => timers.isFakeTimers(),
  getTimerCount: () => timers.getTimerCount(),
  getMockedSystemTime: () => timers.getMockedSystemTime(),
  getRealSystemTime: () => timers.getRealSystemTime(),
  spyOn,
  fn,
  when,
  isWhenChain,
  isMockFunction,
  waitFor: (callback, options) => wait(callback, options, 'waitFor', () => true, false),
  waitUntil: (callback, options) => wait(callback, options, 'waitUntil', Boolean, true),
  /** Errors in `fn` show where it was called. */
  defineHelper: fn =>
    function __VITEST_HELPER__(...args) {
      const result = fn.apply(this, args)
      if (!result || typeof result !== 'object' || typeof result.then !== 'function') return result
      const origin = new Error('STACK_TRACE_ERROR')
      return (async function __VITEST_HELPER__() {
        try {
          return await result
        } catch (error) {
          throw error instanceof Error && !error.stack?.includes('__VITEST_HELPER__') ? moveTo(error, origin) : error
        }
      })()
    },
  hoisted(factory) {
    if (typeof factory !== 'function') throw new TypeError(`"vi.hoisted" factory value must be function, received "${typeof factory}"`)
    return factory()
  },
  mock: (path, factory) => mock('mock', path, factory),
  unmock(path) {
    checkPath('unmock', path)
    modules.unmock(path, caller())
  },
  doMock(path, factory) {
    mock('doMock', path, factory)
    const importer = caller()
    return Symbol.dispose ? { [Symbol.dispose]: () => modules.unmock(path, importer) } : {}
  },
  doUnmock(path) {
    checkPath('doUnmock', path)
    modules.unmock(path, caller())
  },
  importActual: async path => modules.importActual(path, caller()),
  importMock: async path => modules.importMock(path, caller()),
  mockObject: (value, options) => automock({ value }, { type: options?.spy ? 'autospy' : 'automock' }).value,
  mocked: item => item,
  stubGlobal(name, value) {
    if (!globals.has(name)) globals.set(name, Object.getOwnPropertyDescriptor(globalThis, name))
    Object.defineProperty(globalThis, name, { value, writable: true, configurable: true, enumerable: true })
    return vi
  },
  unstubAllGlobals() {
    for (const [name, original] of globals) {
      if (original) Object.defineProperty(globalThis, name, original)
      else Reflect.deleteProperty(globalThis, name)
    }
    globals.clear()
    return vi
  },
  stubEnv(name, value) {
    if (!variables.has(name)) variables.set(name, env[name])
    if (value === undefined) delete env[name]
    else env[name] = ['PROD', 'DEV', 'SSR'].includes(name) ? value : String(value)
    return vi
  },
  unstubAllEnvs() {
    for (const [name, original] of variables) {
      if (original === undefined) delete env[name]
      else env[name] = original
    }
    variables.clear()
    return vi
  },
  resetModules() {
    modules.reset()
    return vi
  },
  dynamicImportSettled,
  setConfig(changes) {
    configBefore ??= { ...config }
    Object.assign(config, changes)
  },
  resetConfig() {
    if (configBefore) Object.assign(config, configBefore)
  },
}

hooks.tick = interval => {
  if (timers.isFakeTimers()) timers.advanceTimersByTime(interval)
}

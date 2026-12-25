// milon's mock functions, with the behaviour of `vi.fn`, `vi.spyOn` and `vi.when`.

import { equals, iterableEquality } from './equals.mjs'
import { format, plugins } from './pretty.mjs'

// Tests can spy on these, and every mock uses them inside.
const uncurry = Function.prototype.bind.bind(Function.prototype.call)
const { apply, construct, deleteProperty, ownKeys } = Reflect
const { defineProperty, getOwnPropertyDescriptor, getPrototypeOf, setPrototypeOf } = Object
const push = uncurry(Array.prototype.push)
const shift = uncurry(Array.prototype.shift)
const at = uncurry(Array.prototype.at)
const includes = uncurry(String.prototype.includes)
const add = uncurry(Set.prototype.add)
const remove = uncurry(Set.prototype.delete)
const get = uncurry(WeakMap.prototype.get)
const set = uncurry(WeakMap.prototype.set)

// Only the mocks that changed need work in `clearAllMocks` and `resetAllMocks`.
const used = new Set()
const configured = new Set()
const restores = new Set()
const configs = new WeakMap()
const mocksByState = new WeakMap()
let order = 1

export function isMockFunction(value) {
  return typeof value === 'function' && '_isMockFunction' in value && value._isMockFunction === true
}

export function clearAllMocks() {
  for (const mock of used) mock.mockClear()
}

export function resetAllMocks() {
  for (const mock of used) mock.mockReset()
  for (const mock of configured) mock.mockReset()
}

export function restoreAllMocks() {
  for (const restore of restores) restore()
  restores.clear()
}

export function forgetAll() {
  used.clear()
  configured.clear()
  restores.clear()
  order = 1
}

export function fn(implementation) {
  if (implementation != null && isMockFunction(implementation)) return implementation
  return createMockInstance({ mockImplementation: implementation, resetToMockImplementation: true })
}

export function spyOn(object, key, accessType) {
  check(object != null, 'The vi.spyOn() function could not find an object to spy upon. The first argument must be defined.')
  check(typeof object === 'object' || typeof object === 'function', 'Vitest cannot spy on a primitive value.')

  const [owner, descriptor] = findProperty(object, key) || []
  check(descriptor || key in object, `The property "${String(key)}" is not defined on the ${typeof object}.`)

  let access = accessType || 'value'
  // Vite keeps the exports of a module behind getters.
  const behindGetter = access === 'value' && !!descriptor && descriptor.value == null && !!descriptor.get
  if (behindGetter) access = 'get'

  let original
  if (descriptor) {
    original = descriptor[access]
    // A proxy can report no value and still answer to a read.
    if (original == null && access === 'value') original = object[key]
  } else if (access !== 'value') {
    original = () => object[key]
  } else {
    original = object[key]
  }

  const implementation = behindGetter && original ? original() : original
  const type = typeof implementation
  check(type === 'function' || (access !== 'value' && original == null), `vi.spyOn() can only spy on a function. Received ${type}.`)
  if (isMockFunction(implementation)) return implementation

  const replace = (next) => {
    const { value, ...changed } = descriptor || { configurable: true, writable: true }
    if (access !== 'value') delete changed.writable
    changed[access] = next
    defineProperty(object, key, changed)
  }
  const restore = () => {
    // An inherited member only has to lose the copy that hides it.
    if (owner !== object) deleteProperty(object, key)
    else if (descriptor && !original) defineProperty(object, key, descriptor)
    else replace(original)
  }

  const mock = createMockInstance({ restore, originalImplementation: implementation, resetToMockName: true })
  try {
    replace(behindGetter ? () => mock : mock)
  } catch (error) {
    if (error instanceof TypeError && object[Symbol.toStringTag] === 'Module' && isFrozenExport(error.message)) {
      throw new TypeError(`Cannot spy on export "${String(key)}". Module namespace is not configurable in ESM. See: https://vitest.dev/guide/mocking/modules#mocking-a-module`, { cause: error })
    }
    throw error
  }
  return mock
}

function isFrozenExport(message) {
  return includes(message, 'Cannot redefine property')
    || includes(message, 'Cannot replace module namespace')
    || includes(message, "can't redefine non-configurable property")
}

function check(condition, message) {
  if (!condition) throw new Error(message)
}

// The object in the prototype chain that has the property, and its descriptor.
function findProperty(object, key) {
  for (let owner = object; owner !== null; owner = getPrototypeOf(owner)) {
    const descriptor = getOwnPropertyDescriptor(owner, key)
    if (descriptor) return [owner, descriptor]
  }
}

// The options that the automocker adds are `prototypeMembers`, `name` and
// `keepMembersImplementation`.
export function createMockInstance(options = {}) {
  const { originalImplementation, mockImplementation, restore, resetToMockImplementation, resetToMockName, prototypeMembers } = options
  if (restore) add(restores, restore)

  const config = { implementation: undefined, original: originalImplementation, name: 'vi.fn()', once: [] }
  const state = createState()
  const mock = createFunction(config, state, options)
  const length = (mockImplementation || originalImplementation)?.length ?? 0
  defineProperty(mock, 'length', { writable: true, enumerable: false, configurable: true, value: length })
  if (resetToMockName) config.name = mock.name || 'vi.fn()'
  set(configs, mock, config)
  set(mocksByState, state, mock)

  // `instanceof` has to work before the first `new`. Automocked classes keep
  // their own prototype, which holds the mocked methods.
  const syncPrototype = () => {
    if (!prototypeMembers?.length) inheritPrototype(mock, config.once[0] || config.implementation || originalImplementation)
  }
  const changed = () => add(configured, mock)

  mock._isMockFunction = true
  mock.getMockImplementation = () => config.once[0] || config.implementation
  defineProperty(mock, 'mock', { configurable: false, enumerable: true, writable: false, value: state })

  mock.mockImplementation = function mockImplementation(implementation) {
    changed()
    config.implementation = implementation
    syncPrototype()
    return mock
  }
  mock.mockImplementationOnce = function mockImplementationOnce(implementation) {
    changed()
    push(config.once, implementation)
    syncPrototype()
    return mock
  }
  mock.withImplementation = function withImplementation(implementation, callback) {
    changed()
    const { implementation: previous, once } = config
    const putBack = () => {
      config.implementation = previous
      config.once = once
      changed()
      syncPrototype()
    }
    config.implementation = implementation
    config.once = []
    syncPrototype()
    const result = callback()
    if (typeof result === 'object' && typeof result?.then === 'function') {
      return result.then(() => {
        putBack()
        return mock
      })
    }
    putBack()
    return mock
  }
  mock.mockReturnThis = function mockReturnThis() {
    return mock.mockImplementation(function () {
      return this
    })
  }
  mock.mockReturnValue = function mockReturnValue(value) {
    return mock.mockImplementation(plain('mockReturnValue', () => value))
  }
  mock.mockReturnValueOnce = function mockReturnValueOnce(value) {
    return mock.mockImplementationOnce(plain('mockReturnValueOnce', () => value))
  }
  mock.mockThrow = function mockThrow(value) {
    return mock.mockImplementation(thrower(value))
  }
  mock.mockThrowOnce = function mockThrowOnce(value) {
    return mock.mockImplementationOnce(thrower(value))
  }
  mock.mockResolvedValue = function mockResolvedValue(value) {
    return mock.mockImplementation(plain('mockResolvedValue', () => Promise.resolve(value)))
  }
  mock.mockResolvedValueOnce = function mockResolvedValueOnce(value) {
    return mock.mockImplementationOnce(plain('mockResolvedValueOnce', () => Promise.resolve(value)))
  }
  mock.mockRejectedValue = function mockRejectedValue(value) {
    return mock.mockImplementation(plain('mockRejectedValue', () => Promise.reject(value)))
  }
  mock.mockRejectedValueOnce = function mockRejectedValueOnce(value) {
    return mock.mockImplementationOnce(plain('mockRejectedValueOnce', () => Promise.reject(value)))
  }
  mock.mockClear = function mockClear() {
    clearState(state)
    remove(used, mock)
    return mock
  }
  mock.mockReset = function mockReset() {
    mock.mockClear()
    config.implementation = resetToMockImplementation ? mockImplementation : undefined
    config.name = resetToMockName ? mock.name || 'vi.fn()' : 'vi.fn()'
    config.once = []
    remove(configured, mock)
    syncPrototype()
    return mock
  }
  mock.mockRestore = function mockRestore() {
    mock.mockReset()
    return restore?.()
  }
  mock.mockName = function mockName(name) {
    if (typeof name === 'string') {
      changed()
      config.name = name
    }
    return mock
  }
  mock.getMockName = function getMockName() {
    return config.name || 'vi.fn()'
  }
  if (Symbol.dispose) mock[Symbol.dispose] = () => mock.mockRestore()

  if (mockImplementation) mock.mockImplementation(mockImplementation)
  else syncPrototype()
  return mock
}

// A shorthand has no instance to give, so `new` is a mistake.
function plain(shorthand, value) {
  return function () {
    if (new.target) {
      throw new TypeError(`Cannot use \`${shorthand}\` when called with \`new\`. Use \`mockImplementation\` with a \`class\` keyword instead. See https://vitest.dev/api/mock#class-support for more information.`)
    }
    return value()
  }
}

function thrower(value) {
  return function () {
    throw value
  }
}

function createState() {
  const state = {
    calls: [],
    contexts: [],
    instances: [],
    invocationCallOrder: [],
    settledResults: [],
    results: [],
    get lastCall() {
      return at(state.calls, -1)
    },
  }
  return state
}

function clearState(state) {
  state.calls = []
  state.contexts = []
  state.instances = []
  state.invocationCallOrder = []
  state.results = []
  state.settledResults = []
}

// Writes one call to the mock, and to the prototype method that it stands for.
function record(states, call, context) {
  const places = []
  for (let i = 0; i < states.length; i++) {
    const state = states[i]
    push(state.calls, call.args)
    push(state.invocationCallOrder, call.order)
    push(state.results, call.result)
    push(state.settledResults, call.settled)
    push(places, [state, push(state.instances, context) - 1, push(state.contexts, context) - 1])
  }
  return places
}

function createFunction(config, state, { name, originalImplementation, mockImplementation, prototypeState, prototypeConfig, keepMembersImplementation, prototypeMembers = [] }) {
  const prototypeMock = prototypeState && get(mocksByState, prototypeState)
  const states = prototypeState ? [state, prototypeState] : [state]
  const title = name || originalImplementation?.name || 'Mock'
  const noop = function () {}
  // The key of the object gives the function its name.
  const mock = {
    [title]: function (...args) {
      add(used, mock)
      if (prototypeMock) add(used, prototypeMock)

      const result = { type: 'incomplete', value: undefined }
      const settled = { type: 'incomplete', value: undefined }
      const places = record(states, { args, order: order++, result, settled }, new.target ? undefined : this)
      const implementation = shift(config.once)
        || config.implementation
        || (prototypeConfig && shift(prototypeConfig.once))
        || prototypeConfig?.implementation
        || config.original
        || noop

      let returned
      try {
        if (new.target) {
          // A used up `mockImplementationOnce` can change the class.
          if (prototypeMembers.length === 0) inheritPrototype(mock, implementation === noop ? undefined : implementation)
          returned = construct(implementation, args, new.target)
          mockMembers(returned, mock, prototypeMembers, keepMembersImplementation)
        } else {
          returned = apply(implementation, this, args)
        }
      } catch (error) {
        result.type = 'throw'
        result.value = error
        settled.type = 'rejected'
        settled.value = error
        if (error instanceof TypeError && includes(error.message, 'is not a constructor')) {
          console.warn(`[vitest] The ${mock.getMockName()} mock did not use 'function' or 'class' in its implementation, see https://vitest.dev/api/vi#vi-spyon for examples.`)
        }
        throw error
      }

      result.type = 'return'
      result.value = returned
      if (new.target) {
        for (let i = 0; i < places.length; i++) {
          const [target, instance, context] = places[i]
          target.instances[instance] = returned
          target.contexts[context] = returned
        }
      }
      if (returned instanceof Promise) {
        returned.then(
          (value) => {
            settled.type = 'fulfilled'
            settled.value = value
          },
          (reason) => {
            settled.type = 'rejected'
            settled.value = reason
          },
        )
      } else {
        settled.type = 'fulfilled'
        settled.value = returned
      }
      return returned
    },
  }[title]

  const source = config.original || mockImplementation
  if (source) copyStatics(mock, source)
  return mock
}

// Each instance of an automocked class gets its own methods, which also report
// to the method of the prototype.
function mockMembers(instance, mock, members, keep) {
  for (const key of members) {
    const shared = instance[key]
    // The class that extends this one replaced the method.
    if (shared !== mock.prototype[key]) continue
    const isMock = isMockFunction(shared)
    const sharedConfig = isMock ? get(configs, shared) : undefined
    instance[key] = createMockInstance({
      originalImplementation: keep ? sharedConfig?.original : undefined,
      prototypeState: isMock ? shared.mock : undefined,
      prototypeConfig: sharedConfig,
      keepMembersImplementation: keep,
    })
  }
}

let inherits = true
/** Before Vitest 5, instances of a mocked class had none of its methods. */
export const inheritPrototypes = on => (inherits = on)

function inheritPrototype(mock, implementation) {
  if (!inherits) return
  const own = mock.prototype
  if (own == null) return
  const parent = implementation?.prototype ?? Object.prototype
  if (own !== parent && getPrototypeOf(own) !== parent) setPrototypeOf(own, parent)
}

const notCopied = new Set(['length', 'name', 'prototype', Symbol.for('nodejs.util.promisify.custom')])

function copyStatics(mock, source) {
  const seen = new Set()
  for (let owner = source; owner && owner !== Object.prototype && owner !== Function.prototype; owner = getPrototypeOf(owner)) {
    for (const key of ownKeys(owner)) {
      if (seen.has(key) || notCopied.has(key)) continue
      seen.add(key)
      if (!findProperty(mock, key)) defineProperty(mock, key, getOwnPropertyDescriptor(owner, key))
    }
  }
}

// `vi.when`: what a mock does depends on its arguments.

const whenChain = Symbol.for('$$vitest:when')

export function isWhenChain(value) {
  try {
    return Reflect.has(value, whenChain)
  } catch {
    return false
  }
}

function markChain(object) {
  Reflect.defineProperty(object, whenChain, {})
  return object
}

// `expect.addEqualityTesters` keeps them here, as Jest does.
function testers() {
  const custom = globalThis[Symbol.for('$$jest-matchers-object')]?.customEqualityTesters ?? []
  return [...custom, iterableEquality]
}

function print(value) {
  return format(value, { maxDepth: 10, plugins: Object.values(plugins) })
}

// The name of each action, as `thenReturn` and `thenReturnOnce`.
const actionTypes = { thenThrow: 'throw', thenReturn: 'return', thenResolve: 'resolve', thenReject: 'reject' }

function perform({ type, value }) {
  if (type === 'return') return value
  if (type === 'throw') throw value
  return type === 'resolve' ? Promise.resolve(value) : Promise.reject(value)
}

function unmatched(option, original) {
  if (typeof option === 'function') return option
  if (option !== 'throw') return original
  return (...args) => {
    throw new Error(`vi.when: no behavior defined when called with [${args.map(print).join(', ')}]`)
  }
}

export function when(spy, options) {
  if (!isMockFunction(spy)) throw new TypeError('vi.when: the argument must be a mock function created with `vi.fn()` or `vi.spyOn()`')

  const behaviors = []
  const original = spy.getMockImplementation()
  const find = (args) => {
    const custom = testers()
    return behaviors.find((behavior) => equals(args, behavior.args, custom))
  }

  spy.mockImplementation((...args) => {
    // The last action that still has a use wins.
    const action = find(args)?.actions.findLast((action) => !(action.remaining === 0 && action.called))
    if (!action) return unmatched(options?.onUnmatched, original)?.(...args)
    action.remaining -= 1
    action.called = true
    return perform(action)
  })

  const chain = markChain({
    calledWith: (...args) => {
      let behavior = find(args)
      if (!behavior) push(behaviors, behavior = { args, actions: [] })
      return addActions(chain, behavior)
    },
    _getDiagnostics: () => diagnose(behaviors),
  })
  if (Symbol.dispose) chain[Symbol.dispose] = () => spy.mockImplementation(original ?? (() => {}))
  return chain
}

function addActions(chain, behavior) {
  const next = markChain({ ...chain })
  for (const [method, type] of Object.entries(actionTypes)) {
    const append = (value, times) => {
      push(behavior.actions, { type, value, times, remaining: times, called: false })
      return next
    }
    next[method] = (value, options) => {
      if (typeof options?.times === 'number' && options.times <= 0) throw new RangeError('vi.when: `times` option must be greater than 0')
      return append(value, options?.times ?? Infinity)
    }
    next[`${method}Once`] = (value) => append(value, 1)
  }
  return next
}

// An action with no limit is used up once it was called.
function isUsedUp(action) {
  return action.remaining === 0 || (action.remaining === Infinity && action.called)
}

// What `toHaveBeenExhausted` shows.
function diagnose(behaviors) {
  const pending = behaviors.filter(({ actions }) => actions.length === 0 || actions.some((action) => !isUsedUp(action)))
  return {
    isExhausted: behaviors.length !== 0 && pending.length === 0,
    pendingBehaviors: pending.map(describe).join('\n\n'),
  }
}

function describe({ args, actions }) {
  const call = `calledWith(${args.map(print).join(', ')})`
  if (actions.length === 0) return `${call}  → no actions`

  const lines = actions.map((action, index) => {
    const method = Object.keys(actionTypes).find((name) => actionTypes[name] === action.type)
    const limit = action.times === Infinity ? '' : `, { times: ${action.times} }`
    const hidden = !isUsedUp(action) && actions.slice(index + 1).some((later) => later.times === Infinity)
    return {
      left: `  ${isUsedUp(action) ? '✓' : '✗'} ${method}(${print(action.value)}${limit})`,
      right: status(action) + (hidden ? '  → unreachable action' : ''),
    }
  })
  const width = Math.max(...lines.map((line) => line.left.length))
  return [call, ...lines.map((line) => line.left.padEnd(width + 2) + line.right)].join('\n')
}

function status(action) {
  if (isUsedUp(action)) return action.remaining === Infinity ? 'exhausted' : `exhausted (${action.times} of ${action.times})`
  return action.remaining === Infinity ? 'never called' : `${action.remaining} remaining (out of ${action.times})`
}

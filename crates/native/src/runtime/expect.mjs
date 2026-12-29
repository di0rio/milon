// `expect` as Vitest has it: chai, the matchers of Jest, and what Vitest adds to both.

import * as chai from './chai.mjs'
import { diff, diffValues, printDiffOrStringify, stringify } from './diff.mjs'
import {
  AsymmetricMatcher, arrayBufferEquality, customTesters, equals, inChain, isError, iterableEquality, matchers as asymmetric,
  negated, ownKeys, sparseArrayEquality, subsetEquality, typeEquality,
} from './equals.mjs'
import { matchSnapshot, addSerializer } from './snapshot.mjs'
import { isMockFunction } from './spy.mjs'

export { chai }
export const { assert } = chai
export const should = chai.should

// Tests replace these.
const { setTimeout, clearTimeout } = globalThis

/** Filled by the runner and by `vi`, which this file cannot import. */
export const hooks = {
  /** The test that runs now, for the `expect` that is bound to none. */
  currentTest: () => undefined,
  /** `expect.poll` of the config. */
  poll: {},
  /** `diff` of the config. */
  diff: undefined,
  /** Moves fake timers on while `expect.poll` waits. */
  tick: interval => {},
  /** Gives the run to Vitest's own engine, for what milon does not have. */
  unfit: what => {},
  /** The version of Vitest that the project uses. Some rules changed in 5. */
  major: 5,
}

const { AssertionError } = chai
const flag = chai.util.flag

// ---- Printing ----------------------------------------------------------------------------------

// Failure messages have no colours here: the reporter adds its own.
const plain = text => String(text)
const visible = text => text.replace(/\s+$/gm, spaces => '·'.repeat(spaces.length))
const print = value => visible(stringify(value))
const typeName = value => Object.prototype.toString.call(value).slice(8, -1)

const ordinal = i => {
  const ends = i % 100 >= 11 && i % 100 <= 13 ? 'th' : (['st', 'nd', 'rd'][(i % 10) - 1] ?? 'th')
  return `${i}${ends}`
}

/** A short print of one value, for the middle of a sentence or of a title. */
export function inspect(value, { truncate = 40 } = {}) {
  const threshold = truncate ?? 0
  const options = { singleQuote: true, quoteKeys: false, min: true, spacingInner: ' ', spacingOuter: ' ', printBasicPrototype: false, compareKeys: null }
  const full = stringify(value, undefined, { ...options, maxLength: threshold || undefined })
  if (threshold === 0 || full.length <= threshold) return full
  if (typeof value === 'string') {
    let end = threshold - 1
    // Half of a surrogate pair is not a character.
    if (end > 0 && full[end - 1] >= '\ud800' && full[end - 1] <= '\udbff') end--
    return `'${full.slice(1, end)}…'`
  }
  if (!['Array', 'Object', 'Set', 'Map'].includes(typeName(value))) return stringify(value, undefined, { ...options, maxDepth: 0 })
  // As many entries as fit.
  const wide = maxWidth => stringify(value, undefined, { ...options, maxDepth: 1, maxWidth })
  let low = 0
  let high = threshold
  while (low + 1 < high) {
    const middle = Math.floor((low + high) / 2)
    if (wide(middle).length <= threshold) low = middle
    else high = middle
  }
  return wide(low)
}

function formatText(value, show) {
  if (typeof value === 'bigint') return `${value}n`
  if (Object.is(value, -0)) return '-0'
  if (typeof value !== 'object' || value === null) return String(value)
  return typeof value.toString === 'function' && value.toString !== Object.prototype.toString ? value.toString() : show(value)
}

const formats = {
  s: formatText,
  d: value => (typeof value === 'bigint' ? `${value}n` : typeof value === 'symbol' ? 'NaN' : Number(value).toString()),
  i: value => (typeof value === 'bigint' ? `${value}n` : Number.parseInt(String(value)).toString()),
  f: value => Number.parseFloat(String(value)).toString(),
  o: (value, show) => show(value),
  O: (value, show) => show(value),
  c: () => '',
  j: value => {
    try {
      return JSON.stringify(value)
    } catch (error) {
      if (/circular structure|cyclic structures|cyclic object/.test(error.message)) return '[Circular]'
      throw error
    }
  },
}

/** As Vitest 4 shows a value in a title: by chai, and whole. */
function inspectAll(value) {
  const { truncateThreshold } = chai.config
  chai.config.truncateThreshold = 0
  try {
    return chai.util.inspect(value)
  } finally {
    chai.config.truncateThreshold = truncateThreshold
  }
}

/** `console.log` style formatting, for the titles of `it.each`. */
export function formatMessage([template, ...args], options) {
  const show = value => (hooks.major < 5 ? inspectAll(value) : inspect(value, options))
  if (typeof template !== 'string') return [template, ...args].map(show).join(' ')
  let next = 0
  let text = template.replace(/%[sdjifoOc%]/g, found => {
    if (found === '%%') return '%'
    return next < args.length ? formats[found[1]](args[next++], show) : found
  })
  for (const value of args.slice(next)) {
    text += ` ${value === null || typeof value !== 'object' ? String(value) : show(value)}`
  }
  return text
}

function matcherHint(name, received = 'received', expected = 'expected', options = {}) {
  const { comment = '', isDirectExpectCall = false, isNot = false, promise = '', secondArgument = '' } = options
  let hint = ''
  let pending = 'expect'
  if (!isDirectExpectCall && received !== '') {
    hint += `${pending}(${received}`
    pending = ')'
  }
  if (promise !== '') {
    hint += `${pending}.${promise}`
    pending = ''
  }
  if (isNot) {
    hint += `${pending}.not`
    pending = ''
  }
  // Names with a period are the old way, and bring their own.
  if (name.includes('.')) pending += name
  else {
    hint += `${pending}.${name}`
    pending = ''
  }
  if (expected === '') pending += '()'
  else {
    hint += `${pending}(${expected}${secondArgument && `, ${secondArgument}`}`
    pending = ')'
  }
  if (comment !== '') pending += ` // ${comment}`
  return hint + pending
}

// ---- Diffs -------------------------------------------------------------------------------------

/** Adds `diff` to an error that says what it got and what it wanted. A test can throw anything. */
export function describeError(error, seen = new Set()) {
  if (!error || typeof error !== 'object') return { message: String(error) }
  if (seen.has(error)) return error
  seen.add(error)
  if (error.showDiff || (error.showDiff === undefined && error.expected !== undefined && error.actual !== undefined)) {
    error.diff = printDiffOrStringify(error.actual, error.expected, { ...hooks.diff, ...error.diffOptions })
  }
  if (error.cause && typeof error.cause === 'object') describeError(error.cause, seen)
  return error
}

/** The diff of one call or result of a spy with what was wanted. */
function spyDiff(wanted, got) {
  // Two strings are still compared line by line here.
  const lines = typeof wanted === 'string' && typeof got === 'string' ? diffValues : diff
  return lines(wanted, got, { omitAnnotationLines: true })
}

// ---- State -------------------------------------------------------------------------------------

const states = new WeakMap()
const registry = Object.create(null)
export const custom = Object.create(null)
let globalExpectFunction

// Packages such as jest-dom reach Vitest by these names.
for (const [name, get] of [
  ['matchers-object', () => states],
  ['$$jest-matchers-object', () => ({ state: states.get(globalThis[Symbol.for('expect-global')]), matchers: registry, customEqualityTesters: customTesters })],
  ['asymmetric-matchers-object', () => custom],
]) Object.defineProperty(globalThis, Symbol.for(name), { configurable: true, get })

const getState = expect => states.get(expect)

function setState(state, expect) {
  const current = states.get(expect)
  // Descriptors, so that `testPath` stays a getter.
  const next = Object.defineProperties(current || {}, Object.getOwnPropertyDescriptors(state))
  if (!current) states.set(expect, next)
}

function addTesters(testers) {
  if (!Array.isArray(testers)) throw new TypeError(`expect.customEqualityTesters: Must be set to an array of Testers. Was given "${typeName(testers)}"`)
  customTesters.push(...testers)
}

// ---- Async assertions and `soft` ---------------------------------------------------------------

function fail(test, error) {
  test.result ||= { state: 'fail' }
  test.result.state = 'fail'
  test.result.errors ||= []
  test.result.errors.push(describeError(error))
}

const isThenable = value => !!value && typeof value === 'object' && typeof value.then === 'function'

function sentence(assertion, hasArgs) {
  const soft = flag(assertion, 'soft') ? '.soft' : ''
  const promise = flag(assertion, 'promise')
  const not = flag(assertion, 'negate') ? 'not.' : ''
  return `expect${soft}(actual)${promise ? `.${promise}` : ''}.${not}${flag(assertion, '_name')}(${hasArgs ? 'expected' : ''})`
}

const copyStack = (target, source) => {
  if (source.stack !== undefined) target.stack = source.stack.replace(source.message, target.message)
  return target
}

/** A promise that knows whether anybody waited for it. */
function watched(start, onUse) {
  const use = method => (...args) => {
    onUse()
    return start()[method](...args)
  }
  return { then: use('then'), catch: use('catch'), finally: use('finally'), [Symbol.toStringTag]: 'Promise' }
}

/** The runner waits for `test.promises`, and runs `test.onFinished` when the test ends. */
function remember(test, promise, name, place, soft) {
  if (!test) return promise
  let kept = promise.finally(() => {
    const index = test.promises?.indexOf(kept) ?? -1
    if (index !== -1) test.promises.splice(index, 1)
  })
  if (soft) kept = kept.then(() => {}, error => fail(test, error))
  test.promises ??= []
  test.promises.push(kept)
  let used = false
  test.onFinished ??= []
  test.onFinished.push(() => {
    if (used) return
    if (hooks.major < 5) {
      console.warn(`Promise returned by \`${name}\` was not awaited. Vitest currently auto-awaits hanging assertions at the end of the test, but this will cause the test to fail in the next Vitest major. Please remember to await the assertion.\n${place.stack}`)
      return
    }
    const error = new Error(`Promise returned by \`${name}\` was not awaited. This assertion is asynchronous and must be awaited; otherwise, it is not guaranteed to complete before the test finishes:\n\nawait ${name}\n`)
    if (place.stack) error.stack = place.stack.replace(place.message, error.message)
    throw error
  })
  return watched(() => kept, () => (used = true))
}

/** Gives the matcher its name, and keeps going after a failure of `expect.soft`. */
function wrap(name, matcher) {
  return function (...args) {
    if (name !== 'withTest') flag(this, '_name', name)
    if (!flag(this, 'soft') || flag(this, 'promise')) return matcher.apply(this, args)
    const test = flag(this, 'vitest-test')
    if (!test) throw new Error('expect.soft() can only be used inside a test')
    try {
      const result = matcher.apply(this, args)
      return isThenable(result) ? result.then(() => {}, error => fail(test, error)) : result
    } catch (error) {
      fail(test, error)
    }
  }
}

const Assertion = chai.Assertion.prototype

/** Adds one matcher under each of its names. */
function def(names, matcher, targets = [Assertion, registry]) {
  for (const name of [names].flat()) {
    const wrapped = wrap(name, matcher)
    for (const target of targets) chai.util.addMethod(target, name, wrapped)
  }
}

// ---- Matchers on values ------------------------------------------------------------------------

const deep = () => [...customTesters, iterableEquality]
const strictly = () => [...customTesters, iterableEquality, typeEquality, sparseArrayEquality, arrayBufferEquality]
const same = (a, b) => equals(a, b, deep())

for (const name of ['throw', 'throws', 'Throw']) {
  chai.util.overwriteMethod(Assertion, name, inner => function (...args) {
    const promise = flag(this, 'promise')
    const object = flag(this, 'object')
    if (promise === 'rejects') {
      flag(this, 'object', () => {
        throw object
      })
    } else if (promise === 'resolves' && typeof object !== 'function') {
      if (flag(this, 'negate')) return
      throw new AssertionError(flag(this, 'message') || "expected promise to throw an error, but it didn't", { showDiff: false }, flag(this, 'ssfi'))
    }
    inner.apply(this, args)
  })
}

def('withTest', function (test) {
  flag(this, 'vitest-test', test)
  return this
})

def('withContext', function (context) {
  for (const key in context) flag(this, key, context[key])
  return this
})

def('toEqual', function (expected) {
  const actual = flag(this, 'object')
  return this.assert(same(actual, expected), 'expected #{this} to deeply equal #{exp}', 'expected #{this} to not deeply equal #{exp}', expected, actual)
})

def('toStrictEqual', function (expected) {
  const actual = flag(this, 'object')
  const pass = equals(actual, expected, strictly(), true)
  return this.assert(pass, 'expected #{this} to strictly equal #{exp}', 'expected #{this} to not strictly equal #{exp}', expected, actual)
})

def('toBe', function (expected) {
  const actual = this._obj
  const pass = Object.is(actual, expected)
  let other = ''
  if (!pass && equals(actual, expected, strictly(), true)) other = 'toStrictEqual'
  else if (!pass && same(actual, expected)) other = 'toEqual'
  let message = 'expected #{this} to be #{exp} // Object.is equality'
  if (other) message += `\n\nIf it should pass with deep equality, replace "toBe" with "${other}"\n\nExpected: #{this}\nReceived: serializes to the same string\n`
  return this.assert(pass, message, 'expected #{this} not to be #{exp} // Object.is equality', expected, actual)
})

const isObject = value => value !== null && typeof value === 'object' && !Array.isArray(value)

/** What of `actual` the diff of `toMatchObject` shows, and how much it leaves out. */
function subsetOf(actual, expected) {
  let stripped = 0
  const seen = new WeakMap()
  const pick = (object, subset) => {
    if (Array.isArray(object)) {
      return Array.isArray(subset) && subset.length === object.length ? subset.map((item, i) => pick(object[i], item)) : object
    }
    if (object instanceof Date || !isObject(object) || !isObject(subset)) return object
    // Equal parts show as expected, so that the diff leaves them alone.
    if (equals(object, subset, [...customTesters, iterableEquality, subsetEquality])) return subset
    const kept = {}
    seen.set(object, kept)
    if (typeof object.constructor?.name === 'string') Object.defineProperty(kept, 'constructor', { enumerable: false, value: object.constructor })
    for (const key of ownKeys(object)) {
      if (inChain(subset, key)) kept[key] = seen.has(object[key]) ? seen.get(object[key]) : pick(object[key], subset[key])
      else if (!seen.has(object[key])) {
        stripped++
        if (isObject(object[key])) stripped += ownKeys(object[key]).length
        pick(object[key], subset[key])
      }
    }
    return ownKeys(kept).length > 0 ? kept : object
  }
  return { subset: pick(actual, expected), stripped }
}

def('toMatchObject', function (expected) {
  const actual = this._obj
  const pass = equals(actual, expected, [...customTesters, iterableEquality, subsetEquality])
  const { subset, stripped } = subsetOf(actual, expected)
  if (pass !== !!flag(this, 'negate')) return
  let message = chai.util.getMessage(this, [pass, 'expected #{this} to match object #{exp}', 'expected #{this} to not match object #{exp}', expected, subset, false])
  if (stripped) message += `\n(${stripped} matching ${stripped === 1 ? 'property' : 'properties'} omitted from actual)`
  throw new AssertionError(message, { showDiff: true, expected, actual: subset })
})

def('toMatch', function (expected) {
  const actual = this._obj
  if (typeof actual !== 'string') throw new TypeError(`.toMatch() expects to receive a string, but got ${typeof actual}`)
  const pass = typeof expected === 'string' ? actual.includes(expected) : actual.match(expected)
  return this.assert(pass, 'expected #{this} to match #{exp}', 'expected #{this} not to match #{exp}', expected, actual)
})

def('toContain', function (item) {
  const actual = this._obj
  if (typeof Node !== 'undefined' && actual instanceof Node) {
    if (!(item instanceof Node)) throw new TypeError(`toContain() expected a DOM node as the argument, but got ${typeof item}`)
    return this.assert(actual.contains(item), 'expected #{this} to contain element #{exp}', 'expected #{this} not to contain element #{exp}', item, actual)
  }
  if (typeof DOMTokenList !== 'undefined' && actual instanceof DOMTokenList) {
    needType(item, 'class name', ['string'])
    const wanted = flag(this, 'negate') ? actual.value.replace(item, '').trim() : `${actual.value} ${item}`
    return this.assert(actual.contains(item), `expected "${actual.value}" to contain "${item}"`, `expected "${actual.value}" not to contain "${item}"`, wanted, actual.value)
  }
  if (typeof actual === 'string' && typeof item === 'string') {
    return this.assert(actual.includes(item), 'expected #{this} to contain #{exp}', 'expected #{this} not to contain #{exp}', item, actual)
  }
  // chai only looks inside arrays, Jest inside anything that can be listed.
  if (actual != null && typeof actual !== 'string') flag(this, 'object', Array.from(actual))
  return this.contain(item)
})

def('toContainEqual', function (expected) {
  const found = Array.from(flag(this, 'object')).some(item => same(item, expected))
  this.assert(found, 'expected #{this} to deep equally contain #{exp}', 'expected #{this} to not deep equally contain #{exp}', expected)
})

// Each one: when it holds, how it reads, what a diff compares with, and how `.not` reads.
for (const [name, holds, text, expected, negatedText = `not ${text}`] of [
  ['toBeTruthy', Boolean, 'to be truthy', true, 'to not be truthy'],
  ['toBeFalsy', value => !value, 'to be falsy', false, 'to not be falsy'],
  ['toBeNaN', Number.isNaN, 'to be NaN', NaN],
  ['toBeUndefined', value => value === undefined, 'to be undefined', undefined],
  ['toBeNull', value => value === null, 'to be null', null],
  ['toBeNullable', value => value == null, 'to be nullish', null],
]) {
  def(name, function () {
    const actual = flag(this, 'object')
    this.assert(holds(actual), `expected #{this} ${text}`, `expected #{this} ${negatedText}`, expected, actual)
  })
}

def('toBeDefined', function () {
  const actual = flag(this, 'object')
  this.assert(actual !== undefined, 'expected #{this} to be defined', 'expected #{this} to be undefined', actual)
})

def('toBeTypeOf', function (expected) {
  const actual = typeof this._obj
  return this.assert(expected === actual, 'expected #{this} to be type of #{exp}', 'expected #{this} not to be type of #{exp}', expected, actual)
})

def('toBeInstanceOf', function (type) {
  return this.instanceOf(type)
})

def('toHaveLength', function (length) {
  return this.have.length(length)
})

function needType(value, name, types) {
  if (!types.includes(typeof value)) throw new TypeError(`${name} value must be ${types.join(' or ')}, received "${typeof value}"`)
}

for (const [name, holds, text] of [
  ['toBeGreaterThan', (a, b) => a > b, 'greater than'],
  ['toBeGreaterThanOrEqual', (a, b) => a >= b, 'greater than or equal to'],
  ['toBeLessThan', (a, b) => a < b, 'less than'],
  ['toBeLessThanOrEqual', (a, b) => a <= b, 'less than or equal to'],
]) {
  def(name, function (expected) {
    const actual = this._obj
    needType(actual, 'actual', ['number', 'bigint'])
    needType(expected, 'expected', ['number', 'bigint'])
    return this.assert(holds(actual, expected), `expected ${actual} to be ${text} ${expected}`, `expected ${actual} to be not ${text} ${expected}`, expected, actual, false)
  })
}

def('toHaveProperty', function (...args) {
  const [path, expected] = args
  const name = Array.isArray(path) ? path.map(key => String(key).replace(/([.[\]])/g, '\\$1')).join('.') : path
  const actual = this._obj
  if (actual == null) throw new TypeError(`.toHaveProperty() expects to receive a valid object, but got ${actual}`)
  const { value, exists } = Object.hasOwn(actual, name) ? { value: actual[name], exists: true } : chai.util.getPathInfo(actual, name)
  const pass = exists && (args.length === 1 || same(expected, value))
  const withValue = args.length === 1 ? '' : ` with value ${inspect(expected)}`
  return this.assert(pass, `expected #{this} to have property "${name}"${withValue}`, `expected #{this} to not have property "${name}"${withValue}`, expected, exists ? value : undefined)
})

def('toBeCloseTo', function (expected, precision = 2) {
  const actual = this._obj
  const endless = expected === actual && (expected === Infinity || expected === -Infinity)
  const limit = endless ? 0 : 10 ** -precision / 2
  const off = endless ? 0 : Math.abs(actual - expected)
  const rest = `received difference is ${off}, but expected ${limit}`
  return this.assert(endless || off < limit, `expected #{this} to be close to #{exp}, ${rest}`, `expected #{this} to not be close to #{exp}, ${rest}`, expected, actual, false)
})

def(['toThrow', 'toThrowError'], function (expected) {
  if (expected === undefined || typeof expected === 'string' || expected instanceof RegExp) return this.throws(expected === '' && hooks.major < 5 ? /^$/ : expected)
  // The name shows in the TypeError of a value that is not a function.
  const obj = this._obj
  const promise = flag(this, 'promise')
  const not = flag(this, 'negate')
  const missed = text => new AssertionError(flag(this, 'message') || text, { showDiff: false }, flag(this, 'ssfi'))
  let thrown = null
  if (promise === 'rejects') thrown = obj
  else if (promise === 'resolves' && typeof obj !== 'function') {
    if (not) return
    throw missed("expected promise to throw an error, but it didn't")
  } else {
    let threw = false
    try {
      obj()
    } catch (error) {
      threw = true
      thrown = error
    }
    if (!threw && !not) throw missed("expected function to throw an error, but it didn't")
  }
  if (typeof expected === 'function') {
    const name = expected.name || expected.prototype.constructor.name
    return this.assert(thrown && thrown instanceof expected, `expected error to be instance of ${name}`, `expected error not to be instance of ${name}`, expected, thrown)
  }
  if (isError(expected)) {
    return this.assert(same(thrown, expected), 'expected a thrown error to be #{exp}', 'expected a thrown error not to be #{exp}', expected, thrown)
  }
  if (typeof expected === 'object' && 'asymmetricMatch' in expected && typeof expected.asymmetricMatch === 'function') {
    return this.assert(thrown && expected.asymmetricMatch(thrown, deep()), 'expected error to match asymmetric matcher', 'expected error not to match asymmetric matcher', expected, thrown)
  }
  return this.assert(same(thrown, expected), 'expected a thrown value to equal #{exp}', 'expected a thrown value not to equal #{exp}', expected, thrown)
})

// ---- Matchers on spies -------------------------------------------------------------------------

function spyOf(assertion) {
  const spy = assertion._obj
  if (!isMockFunction(spy)) throw new TypeError(`${chai.util.inspect(spy)} is not a spy or a call to a spy!`)
  return spy
}

/** Adds to the message what the spy got or gave. Each item is the value and the whole record. */
function withList(message, spy, title, items, wanted) {
  if (items.length) {
    const list = items.map(([value, whole], i) => {
      const text = wanted
        ? spyDiff(wanted, value)
        : stringify(whole).split('\n').map(line => `    ${line}`).join('\n')
      return `  ${ordinal(i + 1)} ${spy.getMockName()} ${title}:\n\n${text}\n`
    })
    message += `\n\nReceived:\n\n${list.join('\n')}`
  }
  return `${message}\n\nNumber of calls: ${spy.mock.calls.length}\n`
}

const callList = (message, spy, wanted) => withList(message, spy, 'call', spy.mock.calls.map(args => [args, args]), wanted)

// Item by item, so that a matcher can stand for `undefined`.
const sameArgs = (a, b) => a.length === b.length && a.every((item, i) => same(item, b[i]))

def(['toHaveBeenCalledTimes', 'toBeCalledTimes'], function (times) {
  const spy = spyOf(this)
  const name = spy.getMockName()
  const count = spy.mock.calls.length
  return this.assert(count === times, `expected "${name}" to be called #{exp} times, but got ${count} times`, `expected "${name}" to not be called #{exp} times`, times, count, false)
})

def('toHaveBeenCalledOnce', function () {
  const spy = spyOf(this)
  const name = spy.getMockName()
  const count = spy.mock.calls.length
  return this.assert(count === 1, `expected "${name}" to be called once, but got ${count} times`, `expected "${name}" to not be called once`, 1, count, false)
})

def(['toHaveBeenCalled', 'toBeCalled'], function () {
  const spy = spyOf(this)
  const name = spy.getMockName()
  const count = spy.mock.calls.length
  const called = count > 0
  if (called !== !!flag(this, 'negate')) return
  const message = chai.util.getMessage(this, [called, `expected "${name}" to be called at least once`, `expected "${name}" to not be called at all, but actually been called ${count} times`, true, called])
  throw new AssertionError(called ? callList(message, spy) : message)
})

for (const [names, once, text] of [
  [['toHaveBeenCalledWith', 'toBeCalledWith'], false, 'called'],
  [['toHaveBeenCalledExactlyOnceWith'], true, 'called once'],
]) {
  def(names, function (...args) {
    const spy = spyOf(this)
    const name = spy.getMockName()
    const pass = spy.mock.calls.some(call => sameArgs(call, args)) && (!once || spy.mock.calls.length === 1)
    if (pass !== !!flag(this, 'negate')) return
    const message = chai.util.getMessage(this, [pass, `expected "${name}" to be ${text} with arguments: #{exp}`, `expected "${name}" to not be ${text} with arguments: #{exp}`, args])
    throw new AssertionError(callList(message, spy, args))
  })
}

def('toHaveBeenNthCalledWith', function (times, ...args) {
  const spy = spyOf(this)
  const call = spy.mock.calls[times - 1]
  const count = spy.mock.calls.length
  const reached = times <= count
  const which = `${ordinal(times)} "${spy.getMockName()}" call`
  this.assert(call && sameArgs(call, args), `expected ${which} to have been called with #{exp}${reached ? '' : `, but called only ${count} times`}`, `expected ${which} to not have been called with #{exp}`, args, call, reached)
})

def('toHaveBeenLastCalledWith', function (...args) {
  const spy = spyOf(this)
  const call = spy.mock.calls.at(-1)
  const which = `last "${spy.getMockName()}" call`
  this.assert(call && sameArgs(call, args), `expected ${which} to have been called with #{exp}`, `expected ${which} to not have been called with #{exp}`, args, call)
})

function before(first, second, needFirst) {
  const a = first.mock.invocationCallOrder
  const b = second.mock.invocationCallOrder
  if (a.length === 0) return !needFirst
  return b.length > 0 && a[0] < b[0]
}

for (const [name, word] of [['toHaveBeenCalledBefore', 'before'], ['toHaveBeenCalledAfter', 'after']]) {
  def(name, function (other, needFirst = true) {
    const spy = spyOf(this)
    if (!isMockFunction(other)) throw new TypeError(`${chai.util.inspect(other)} is not a spy or a call to a spy`)
    const pass = word === 'before' ? before(spy, other, needFirst) : before(other, spy, needFirst)
    const rest = `have been called ${word} "${other.getMockName()}"`
    this.assert(pass, `expected "${spy.getMockName()}" to ${rest}`, `expected "${spy.getMockName()}" to not ${rest}`, other, spy)
  })
}

// `Returned` looks at what each call gave back, `Resolved` at what its promise gave.
for (const kind of [
  {
    word: 'Returned', verb: 'return', past: 'called', success: 'return', results: spy => spy.mock.results,
    tried: spy => spy.mock.calls.length > 0, ok: ({ type }) => type !== 'throw',
    any: ['toHaveReturned', 'toReturn'], times: ['toHaveReturnedTimes', 'toReturnTimes'], with: ['toHaveReturnedWith', 'toReturnWith'],
  },
  {
    word: 'Resolved', verb: 'resolve', past: 'resolved', success: 'fulfilled', results: spy => spy.mock.settledResults,
    tried: spy => spy.mock.settledResults.length > 0, ok: ({ type }) => type === 'fulfilled',
    any: ['toHaveResolved'], times: ['toHaveResolvedTimes'], with: ['toHaveResolvedWith'],
  },
]) {
  const { results, verb } = kind
  const gave = (result, value) => !!result && result.type === kind.success && same(result.value, value)

  def(kind.any, function () {
    const spy = spyOf(this)
    const pass = kind.tried(spy) && results(spy).some(kind.ok)
    const name = spy.getMockName()
    this.assert(pass, `expected "${name}" to be successfully ${kind.past} at least once`, `expected "${name}" to not be successfully ${kind.past}`, pass, !pass, false)
  })

  def(kind.times, function (times) {
    const spy = spyOf(this)
    const pass = results(spy).filter(kind.ok).length === times
    const rest = `be successfully ${kind.past} ${times} times`
    const name = spy.getMockName()
    this.assert(pass, `expected "${name}" to ${rest}`, `expected "${name}" to not ${rest}`, `expected resolved times: ${times}`, `received resolved times: ${pass}`, false)
  })

  def(kind.with, function (value) {
    const spy = spyOf(this)
    const pass = results(spy).some(result => gave(result, value))
    if (pass !== !!flag(this, 'negate')) return
    const name = spy.getMockName()
    const message = chai.util.getMessage(this, [pass, `expected "${name}" to ${verb} with: #{exp} at least once`, `expected "${name}" to not ${verb} with: #{exp}`, value])
    throw new AssertionError(withList(message, spy, 'call return', results(spy).map(result => [result.value, result]), value))
  })

  def(`toHaveLast${kind.word}With`, function (value) {
    const spy = spyOf(this)
    const result = results(spy).at(-1)
    const which = `last "${spy.getMockName()}" call`
    this.assert(gave(result, value), `expected ${which} to ${verb} #{exp}`, `expected ${which} to not ${verb} #{exp}`, value, result?.value)
  })

  def(`toHaveNth${kind.word}With`, function (nth, value) {
    const spy = spyOf(this)
    const result = results(spy)[nth - 1]
    const which = `${ordinal(nth)} call "${spy.getMockName()}" call`
    this.assert(gave(result, value), `expected ${which} to ${verb} #{exp}`, `expected ${which} to not ${verb} #{exp}`, value, result?.value)
  })
}

def('toHaveBeenExhausted', function () {
  const chain = flag(this, 'object')
  if (typeof chain?._getDiagnostics !== 'function') throw new TypeError(`${chai.util.inspect(chain)} is not a \`vi.when\` instance`)
  const { isExhausted, pendingBehaviors } = chain._getDiagnostics()
  const left = isExhausted ? '' : pendingBehaviors.replaceAll(/\n(?!\n)/g, '\n  ')
  this.assert(isExhausted, `expected all behaviors to have been exhausted, but some remain:\n\n  ${left}`, 'expected at least one behavior to remain un-exhausted, but all were')
}, [Assertion])

// The names of sinon-chai. Properties first, then methods.
for (const [name, target, ...args] of [
  ['called', 'toHaveBeenCalled'], ['calledOnce', 'toHaveBeenCalledOnce'],
  ['calledTwice', 'toHaveBeenCalledTimes', 2], ['calledThrice', 'toHaveBeenCalledTimes', 3],
]) {
  chai.util.addProperty(Assertion, name, function () {
    return Assertion[target].call(this, ...args)
  })
}
for (const [name, target] of Object.entries({
  callCount: 'toHaveBeenCalledTimes', calledWith: 'toHaveBeenCalledWith', calledOnceWith: 'toHaveBeenCalledExactlyOnceWith',
  lastCalledWith: 'toHaveBeenLastCalledWith', nthCalledWith: 'toHaveBeenNthCalledWith', returned: 'toHaveReturnedWith',
  returnedWith: 'toHaveReturnedWith', returnedTimes: 'toHaveReturnedTimes', lastReturnedWith: 'toHaveLastReturnedWith',
  nthReturnedWith: 'toHaveNthReturnedWith', calledBefore: 'toHaveBeenCalledBefore', calledAfter: 'toHaveBeenCalledAfter',
})) {
  chai.util.addMethod(Assertion, name, function (...args) {
    return Assertion[target].call(this, ...args)
  })
}

/** Follows the rules of the Vitest in the project. */
export function follow(version) {
  const [major, minor, patch] = version.split('.').map(Number.parseFloat)
  hooks.major = major
  // `returned` compares a value since 5.0.4. Before, it only asked if the mock returned, and in
  // 4.1.0 without a call, so a method would check nothing.
  const returned = function () { return Assertion.toHaveReturned.call(this) }
  if (major === 4 && minor === 1 && patch === 0) chai.util.addProperty(Assertion, 'returned', returned)
  else if (major < 5 || (major === 5 && minor === 0 && patch < 4)) chai.util.addMethod(Assertion, 'returned', returned)
}

// ---- Snapshots ---------------------------------------------------------------------------------

const about = assertion => ({
  test: flag(assertion, 'vitest-test'),
  received: flag(assertion, 'object'),
  isNot: !!flag(assertion, 'negate'),
  promise: flag(assertion, 'promise'),
  message: flag(assertion, 'message'),
  error: flag(assertion, 'error'),
})

for (const name of ['matchSnapshot', 'toMatchSnapshot', 'toMatchInlineSnapshot', 'toThrowErrorMatchingSnapshot', 'toThrowErrorMatchingInlineSnapshot']) {
  def(name, function (...args) {
    return matchSnapshot(about(this), name, args)
  }, [Assertion])
}

chai.util.addMethod(Assertion, 'toMatchFileSnapshot', function (...args) {
  flag(this, '_name', 'toMatchFileSnapshot')
  const info = about(this)
  const result = Promise.resolve(matchSnapshot(info, 'toMatchFileSnapshot', args))
  // After `.resolves`, `soft` is handled there.
  return remember(info.test, result, sentence(this, true), new Error('resolves'), flag(this, 'soft') && !info.promise)
})

// ---- `.resolves` and `.rejects` ----------------------------------------------------------------

/** Every matcher that is called on the result waits for the promise first. */
function later(assertion, place, settle) {
  const test = flag(assertion, 'vitest-test')
  const proxy = new Proxy(assertion, {
    get(target, key, receiver) {
      const member = Reflect.get(target, key, receiver)
      if (typeof member !== 'function') return member instanceof chai.Assertion ? proxy : member
      return (...args) => {
        flag(assertion, '_name', key)
        const promise = settle(() => member.call(assertion, ...args)).catch(error => {
          // The stack of the failure starts where the test asked.
          if (isError(error) && place.stack) error.stack = place.stack.replace(place.message, error.message)
          throw error
        })
        return remember(test, promise, sentence(assertion, !!args.length), place, flag(assertion, 'soft'))
      }
    },
  })
  return proxy
}

function promised(assertion, name, object) {
  const place = new Error(name)
  flag(assertion, 'promise', name)
  flag(assertion, 'error', place)
  if (flag(assertion, 'poll')) throw new SyntaxError(`expect.poll() is not supported in combination with .${name}`)
  if (typeof object?.then !== 'function') throw new TypeError(`You must provide a Promise to expect() when using .${name}, not '${typeof object}'.`)
  return place
}

chai.util.addProperty(Assertion, 'resolves', function () {
  const object = flag(this, 'object')
  const place = promised(this, 'resolves', object)
  return later(this, place, run =>
    Promise.resolve(object).then(
      value => {
        flag(this, 'object', value)
        return run()
      },
      reason => {
        const error = new AssertionError(`promise rejected "${chai.util.inspect(reason)}" instead of resolving`, { showDiff: false })
        error.cause = reason
        throw error
      },
    ))
})

chai.util.addProperty(Assertion, 'rejects', function () {
  const object = flag(this, 'object')
  const wrapper = typeof object === 'function' ? object() : object
  const place = promised(this, 'rejects', wrapper)
  return later(this, place, run =>
    Promise.resolve(wrapper).then(
      value => {
        throw new AssertionError(`promise resolved "${chai.util.inspect(value)}" instead of rejecting`, { showDiff: true, expected: new Error('rejected promise'), actual: value })
      },
      reason => {
        flag(this, 'object', reason)
        return run()
      },
    ))
})

// ---- `expect.poll` -----------------------------------------------------------------------------

const unpollable = ['matchSnapshot', 'toMatchSnapshot', 'toMatchInlineSnapshot', 'toThrowErrorMatchingSnapshot', 'toThrowErrorMatchingInlineSnapshot', 'throws', 'Throw', 'throw', 'toThrow', 'toThrowError']

/** `{ value }` when `promise` settles before `timeout`, else nothing. */
const within = (promise, timeout) => Promise.race([promise.then(value => ({ value })), timeout.then(() => undefined)])

async function retry(assertion, matcher, args, fn, { interval, timeout, message }, place) {
  const controller = new AbortController()
  let timer
  const expired = new Promise(resolve => {
    timer = setTimeout(() => {
      controller.abort()
      resolve()
    }, timeout)
  })
  let last
  // Before Vitest 5, only the start of the last attempt had to be in time.
  const inTime = promise => within(promise, hooks.major < 5 ? new Promise(() => {}) : expired)
  try {
    while (true) {
      const isLast = controller.signal.aborted
      try {
        const got = await inTime(Promise.resolve().then(() => fn({ signal: controller.signal })))
        if (!got) {
          last ??= new Error("expect.poll() function didn't resolve in time.")
          break
        }
        flag(assertion, 'object', got.value)
        const result = await inTime(Promise.resolve().then(() => matcher.apply(assertion, args)))
        if (result) return result.value
        last ??= new Error("expect.poll() assertion didn't resolve in time.")
        break
      } catch (error) {
        last = error
        if (isLast || !(await inTime(new Promise(resolve => setTimeout(resolve, interval))))) break
        hooks.tick(interval)
      }
    }
  } finally {
    clearTimeout(timer)
  }
  last.cause ??= new Error('Matcher did not succeed in time.')
  if (message && typeof last.message === 'string' && !last.message.startsWith(`${message}: `)) {
    try {
      last.message = `${message}: ${last.message}`
    } catch {}
  }
  throw copyStack(last, place)
}

function poll(expect, fn, options = {}) {
  const { interval = hooks.poll.interval ?? 50, timeout = hooks.poll.timeout ?? 1000, message } = options
  const assertion = expect(null, message).withContext({ poll: true })
  const bound = fn.bind(assertion)
  const test = flag(assertion, 'vitest-test')
  if (!test) throw new Error('expect.poll() must be called inside a test')
  const proxy = new Proxy(assertion, {
    get(target, key, receiver) {
      const matcher = Reflect.get(target, key, receiver)
      if (typeof matcher !== 'function') return matcher instanceof chai.Assertion ? proxy : matcher
      if (key === 'assert') return matcher
      if (unpollable.includes(key)) throw new SyntaxError(`expect.poll() is not supported in combination with .${key}(). Use vi.waitFor() if your assertion condition is unstable.`)
      return (...args) => {
        const place = new Error('STACK_TRACE_ERROR')
        let used = false
        let result
        test.onFinished ??= []
        test.onFinished.push(() => {
          if (used) return
          const text = `expect.poll(assertion).${flag(assertion, 'negate') ? 'not.' : ''}${String(key)}()`
          throw copyStack(new Error(`${text} was not awaited. This assertion is asynchronous and must be awaited; otherwise, it is not executed to avoid unhandled rejections:\n\nawait ${text}\n`), place)
        })
        // It only starts when somebody waits, so that nothing fails on its own.
        const start = () => {
          flag(assertion, '_name', key)
          flag(assertion, 'error', place)
          return (result ||= retry(assertion, matcher, args, bound, { interval, timeout, message }, place))
        }
        return watched(start, () => (used = true))
      }
    },
  })
  return proxy
}

// ---- `expect.extend` ---------------------------------------------------------------------------

const utils = () => ({
  EXPECTED_COLOR: plain,
  RECEIVED_COLOR: plain,
  INVERTED_COLOR: plain,
  BOLD_WEIGHT: plain,
  DIM_COLOR: plain,
  diff: diffValues,
  matcherHint,
  printReceived: print,
  printExpected: print,
  printDiffOrStringify,
  printWithType: (name, value, show) => `${name} has type:  ${typeName(value)}\n${name} has value: ${show(value)}`,
  stringify,
  iterableEquality,
  subsetEquality,
})

class ExtendError extends Error {
  constructor(message, actual, expected) {
    super(message)
    this.actual = actual
    this.expected = expected
  }
}

/** `this` inside a custom matcher. */
function matcherState(assertion, expect) {
  const task = flag(assertion, 'vitest-test')
  return {
    ...getState(expect),
    currentTestName: task?.fullTestName ?? '',
    customTesters,
    isNot: flag(assertion, 'negate'),
    utils: utils(),
    promise: flag(assertion, 'promise') || '',
    equals,
    suppressedErrors: [],
    soft: flag(assertion, 'soft'),
    poll: flag(assertion, 'poll'),
    assertion,
    task: task?.type === 'test' ? task : undefined,
  }
}

function extend(expect, matchers) {
  for (const [name, matcher] of Object.entries(matchers)) {
    def(name, function (...args) {
      const state = matcherState(this, expect)
      const prefix = flag(this, 'message')
      const judge = ({ pass, message, actual, expected }) => {
        if (!!pass !== !!state.isNot) return
        throw new ExtendError((prefix ? `${prefix}: ` : '') + message(), actual, expected)
      }
      const result = matcher.call(state, this._obj, ...args)
      return isThenable(result) ? result.then(judge) : judge(result)
    })
    asAsymmetric(expect, name, matcher)
  }
}

/** A custom matcher also works inside `toEqual` and the like. */
function asAsymmetric(expect, name, matcher) {
  class CustomMatcher extends AsymmetricMatcher {
    asymmetricMatch(other, testers) {
      const context = { ...getState(expect), equals, isNot: this.inverse, customTesters: testers || customTesters, utils: utils() }
      return this.answer(matcher.call(context, other, ...this.sample).pass)
    }
    toString() {
      return `${this.inverse ? 'not.' : ''}${name}`
    }
    getExpectedType() {
      return 'any'
    }
    toAsymmetricMatcher() {
      return `${this.toString()}<${this.sample.map(item => stringify(item)).join(', ')}>`
    }
  }
  const make = inverse => (...sample) => new CustomMatcher(sample, inverse)
  const property = value => ({ configurable: true, enumerable: true, writable: true, value })
  const positive = make(false)
  Object.defineProperty(expect, name, property(positive))
  Object.defineProperty(expect.not, name, property(make(true)))
  // So that the `expect` of each test has it too.
  Object.defineProperty(custom, name, property(positive))
}

// ---- `expect` ----------------------------------------------------------------------------------

chai.util.addMethod(chai.expect, 'addSnapshotSerializer', serializer => addSerializer(serializer))
for (const [name, make] of Object.entries(asymmetric)) chai.util.addMethod(chai.expect, name, make)
chai.expect.not = { ...negated }

export function createExpect(test) {
  const expect = (value, message) => {
    setState({ assertionCalls: getState(expect).assertionCalls + 1 }, expect)
    const assertion = chai.expect(value, message)
    const running = test || hooks.currentTest()
    return running ? assertion.withTest(running) : assertion
  }
  Object.assign(expect, chai.expect, custom)
  expect.getState = () => getState(expect)
  expect.setState = state => setState(state, expect)
  const inherited = states.get(globalExpectFunction) || {}
  setState({
    ...inherited,
    assertionCalls: 0,
    isExpectingAssertions: false,
    isExpectingAssertionsError: null,
    expectedAssertionsNumber: null,
    expectedAssertionsNumberErrorGen: null,
    get testPath() {
      return (test || hooks.currentTest())?.file?.filepath
    },
    currentTestName: test ? (test.fullTestName ?? '') : inherited.currentTestName,
  }, expect)
  expect.assert = chai.assert
  expect.extend = matchers => extend(expect, matchers)
  expect.addEqualityTesters = addTesters
  expect.soft = (...args) => expect(...args).withContext({ soft: true })
  expect.poll = (fn, options) => poll(expect, fn, options)
  expect.unreachable = message => {
    chai.assert.fail(`expected${message ? ` "${message}" ` : ' '}not to be reached`)
  }
  expect.assertions = expected => {
    setState({
      expectedAssertionsNumber: expected,
      expectedAssertionsNumberErrorGen: () => new Error(`expected number of assertions to be ${expected}, but got ${getState(expect).assertionCalls}`),
    }, expect)
  }
  expect.hasAssertions = function hasAssertions() {
    const error = new Error('expected any number of assertion, but got none')
    Error.captureStackTrace(error, hasAssertions)
    setState({ isExpectingAssertions: true, isExpectingAssertionsError: error }, expect)
  }
  return expect
}

export const globalExpect = createExpect()
globalExpectFunction = globalExpect
Object.defineProperty(globalThis, Symbol.for('expect-global'), { configurable: true, writable: true, value: globalExpect })

// The two that Vitest takes from jest-extended.
globalExpect.extend({
  toSatisfy(actual, check, message) {
    const pass = check(actual)
    const { printReceived, printExpected, matcherHint } = this.utils
    const wanted = () => message || printExpected(check)
    return {
      pass,
      message: () =>
        pass
          ? `${matcherHint('.not.toSatisfy', 'received', '')}\n\nExpected value to not satisfy:\n${wanted()}\nReceived:\n${printReceived(actual)}`
          : `${matcherHint('.toSatisfy', 'received', '')}\n\nExpected value to satisfy:\n${wanted()}\n\nReceived:\n${printReceived(actual)}`,
    }
  },
  toBeOneOf(actual, expected) {
    const { printReceived, printExpected, matcherHint, iterableEquality } = this.utils
    const testers = [...this.customTesters, iterableEquality]
    const listed = () => [...expected].some(item => this.equals(item, actual, testers))
    let pass
    if (Array.isArray(expected)) pass = expected.length === 0 || listed()
    else if (expected instanceof Set) pass = expected.size === 0 || expected.has(actual) || listed()
    else throw new TypeError(`You must provide an array or set to ${matcherHint('.toBeOneOf')}, not '${typeof expected}'.`)
    return {
      pass,
      message: () =>
        pass
          ? `${matcherHint('.not.toBeOneOf', 'received', '')}\n\nExpected value to not be one of:\n${printExpected(expected)}\nReceived:\n${printReceived(actual)}`
          : `${matcherHint('.toBeOneOf', 'received', '')}\n\nExpected value to be one of:\n${printExpected(expected)}\n\nReceived:\n${printReceived(actual)}`,
    }
  },
})

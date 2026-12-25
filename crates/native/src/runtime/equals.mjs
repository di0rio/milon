// Deep equality as Vitest does it, and the values that match by a rule (`expect.any` and friends).

import { stringify } from './diff.mjs'

/** Added by `expect.addEqualityTesters`. The matchers hand them to `equals`. */
export const customTesters = []

const tag = value => Object.prototype.toString.call(value)
const is = (value, name) => tag(value) === `[object ${name}]`
const own = (object, key) => Object.hasOwn(object, key)
const enumerableSymbols = object =>
  Object.getOwnPropertySymbols(object).filter(key => Object.prototype.propertyIsEnumerable.call(object, key))

export const ownKeys = object => [...Object.keys(object), ...enumerableSymbols(object)]

/** Looks up the prototypes too, but stops at `Object.prototype`. */
export const inChain = (object, key) =>
  !!object && typeof object === 'object' && object !== Object.prototype && (own(object, key) || inChain(Object.getPrototypeOf(object), key))

const isAsymmetric = value => !!value && typeof value === 'object' && 'asymmetricMatch' in value && is(value.asymmetricMatch, 'Function')

export const isError = value => {
  if (Error.isError) return Error.isError(value)
  return ['[object Error]', '[object Exception]', '[object DOMException]'].includes(tag(value)) || value instanceof Error
}

const isDomNode = value =>
  typeof value.nodeType === 'number' && typeof value.nodeName === 'string' && typeof value.isEqualNode === 'function'

export function equals(a, b, testers = [], strict = false) {
  return eq(a, b, [], [], testers || [], strict)
}

/** Testers that compare subsets, which matchers must not inherit. */
const subsetTesters = new WeakSet()

/** The answer of a matcher on one side, or `undefined` when there is none. */
function byRule(a, b, testers) {
  const left = isAsymmetric(a)
  if (left === isAsymmetric(b)) return
  // A matcher says for itself what a subset is.
  const rest = testers.filter(tester => !subsetTesters.has(tester))
  return left ? a.asymmetricMatch(b, rest) : b.asymmetricMatch(a, rest)
}

function eq(a, b, seenA, seenB, testers, strict) {
  const ruled = byRule(a, b, testers)
  if (ruled !== undefined) return ruled
  for (const tester of testers) {
    const result = tester.call({ equals }, a, b, testers)
    if (result !== undefined) return result
  }
  if (a instanceof URL && b instanceof URL) return a.href === b.href
  if (Object.is(a, b)) return true
  if (a === null || b === null) return a === b
  const kind = tag(a)
  if (kind !== tag(b)) return false
  switch (kind) {
    case '[object Boolean]':
    case '[object String]':
    case '[object Number]':
      if (typeof a !== typeof b) return false
      return typeof a === 'object' ? Object.is(a.valueOf(), b.valueOf()) : false
    case '[object Date]':
      return +a === +b || (Number.isNaN(+a) && Number.isNaN(+b))
    case '[object RegExp]':
      return a.source === b.source && a.flags === b.flags
    case '[object Temporal.Duration]':
      return a.toString() === b.toString()
  }
  if (kind.startsWith('[object Temporal.')) return a.equals(b)
  if (typeof a !== 'object' || typeof b !== 'object') return false
  if (isDomNode(a) && isDomNode(b)) return a.isEqualNode(b)
  // Cycles are equal only when both sides loop back to the same depth.
  for (let i = seenA.length - 1; i >= 0; i--) {
    if (seenA[i] === a) return seenB[i] === b
    if (seenB[i] === b) return false
  }
  if (kind === '[object Array]' && a.length !== b.length) return false
  seenA.push(a)
  seenB.push(b)
  const same = (x, y) => eq(x, y, seenA, seenB, testers, strict)
  const result = isError(a) && isError(b) ? sameErrors(a, b, same) : sameKeys(a, b, same, strict)
  seenA.pop()
  seenB.pop()
  return result
}

function sameErrors(a, b, same) {
  if (tag(a) !== tag(b) || a.name !== b.name || a.message !== b.message) return false
  // A cause is only asked for when the expected error has one.
  if (b.cause !== undefined && !same(a.cause, b.cause)) return false
  if (a instanceof AggregateError && b instanceof AggregateError && !same(a.errors, b.errors)) return false
  return same({ ...a }, { ...b })
}

function sameKeys(a, b, same, strict) {
  // Without `strict`, a property that holds `undefined` is as if it were not there.
  const has = (object, key) => own(object, key) && (strict || object[key] !== undefined)
  const keys = object => {
    const names = []
    for (const key in object) if (has(object, key)) names.push(key)
    return names.concat(enumerableSymbols(object))
  }
  const names = keys(a)
  if (keys(b).length !== names.length) return false
  return names.reverse().every(key => has(b, key) && same(a[key], b[key]))
}

const immutable = (value, name) => !!value?.[`@@__IMMUTABLE_${name}__@@`]
const unordered = (value, name) => immutable(value, name) && !immutable(value, 'ORDERED')

/** Immutable.js values say all they hold when they are listed. */
const listedInFull = value =>
  typeof value === 'object' && !Array.isArray(value) &&
  (immutable(value, 'LIST') || !!value['@@__IMMUTABLE_RECORD__@@'] || (immutable(value, 'ORDERED') && (immutable(value, 'KEYED') || immutable(value, 'SET'))))

export function iterableEquality(a, b, testers = [], seenA = [], seenB = []) {
  if (typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) || Array.isArray(b)) return
  if (!a?.[Symbol.iterator] || !b?.[Symbol.iterator]) return
  if (a.constructor !== b.constructor) return false
  for (let i = seenA.length - 1; i >= 0; i--) if (seenA[i] === a) return seenB[i] === b
  const pathA = [...seenA, a]
  const pathB = [...seenB, b]
  // Nested collections come through here again, and remember where they came from.
  const nested = (x, y) => iterableEquality(x, y, [...testers], [...pathA], [...pathB])
  const deeper = [...testers.filter(tester => tester !== iterableEquality), nested]
  const same = (x, y) => equals(x, y, deeper)

  if (a.size !== undefined) {
    if (a.size !== b.size) return false
    if (is(a, 'Set') || unordered(a, 'SET')) return [...a].every(value => b.has(value) || [...b].some(other => same(value, other) === true))
    if (is(a, 'Map') || unordered(a, 'KEYED')) {
      return [...a].every(([key, value]) =>
        (b.has(key) && same(value, b.get(key))) ||
        [...b].some(([otherKey, other]) => same(key, otherKey) === true && same(value, other) === true))
    }
  }
  if (ArrayBuffer.isView(a) && ArrayBuffer.isView(b)) {
    if (a.length !== b.length) return false
    for (let i = 0; i < a.length; i++) if (!Object.is(a[i], b[i]) && !same(a[i], b[i])) return false
    const extra = array => Object.keys(array).slice(array.length).map(key => [key, array[key]])
    return !!same(extra(a), extra(b))
  }
  const others = b[Symbol.iterator]()
  for (const value of a) {
    const next = others.next()
    if (next.done || !same(value, next.value)) return false
  }
  if (!others.next().done) return false
  return listedInFull(a) || same(Object.entries(a), Object.entries(b))
}

export const hasKeys = value =>
  value !== null && typeof value === 'object' && !Array.isArray(value) && !isError(value) &&
  !(value instanceof Date) && !(value instanceof Set) && !(value instanceof Map)

export function subsetEquality(object, subset, testers = []) {
  const rest = testers.filter(tester => tester !== subsetEquality)
  // The objects on the way down, so that a cycle in `subset` ends.
  const seen = new WeakSet()
  const match = (object, subset) => {
    if (!hasKeys(subset)) return
    return Object.keys(subset).every(key => {
      const value = subset[key]
      const nested = value != null && typeof value === 'object'
      if (nested && seen.has(value)) return equals(object[key], value, rest)
      if (nested) seen.add(value)
      const result = object != null && inChain(object, key) && equals(object[key], value, [...rest, match])
      if (nested) seen.delete(value)
      return result
    })
  }
  subsetTesters.add(match)
  return match(object, subset)
}
subsetTesters.add(subsetEquality)

export function typeEquality(a, b) {
  if (a == null || b == null || a.constructor === b.constructor) return
  return false
}

export function arrayBufferEquality(a, b) {
  let left = a
  let right = b
  if (!(a instanceof DataView && b instanceof DataView)) {
    if (!(a instanceof ArrayBuffer) || !(b instanceof ArrayBuffer)) return
    left = new DataView(a)
    right = new DataView(b)
  }
  if (left.byteLength !== right.byteLength) return false
  for (let i = 0; i < left.byteLength; i++) if (left.getUint8(i) !== right.getUint8(i)) return false
  return true
}

export function sparseArrayEquality(a, b, testers = []) {
  if (!Array.isArray(a) || !Array.isArray(b)) return
  // A hole has no key, `undefined` has one.
  return equals(a, b, testers.filter(tester => tester !== sparseArrayEquality), true) && equals(Object.keys(a), Object.keys(b))
}

// ---- Asymmetric matchers -----------------------------------------------------------------------

export class AsymmetricMatcher {
  // Declared in this order, which shows when one is printed as a plain object.
  sample
  inverse
  $$typeof = Symbol.for('jest.asymmetricMatcher')

  constructor(sample, inverse = false) {
    this.sample = sample
    this.inverse = inverse
  }

  /** `expect.not.x` turns the answer around. */
  answer(result) {
    return this.inverse ? !result : result
  }

  named(start, end) {
    return `${start}${this.inverse ? 'Not' : ''}${end}`
  }

  // For `#{this}` in chai messages.
  [Symbol.for('chai/inspect')](options) {
    const result = stringify(this, options.depth, { min: true })
    return result.length <= options.truncate ? result : `${this.toString()}{…}`
  }
}

class Anything extends AsymmetricMatcher {
  asymmetricMatch(other) {
    return other != null
  }
  toString() {
    return 'Anything'
  }
  toAsymmetricMatcher() {
    return 'Anything'
  }
}

const boxed = [String, Number, Boolean, BigInt, Symbol]

const nameOf = type =>
  type.name || (Function.prototype.toString.call(type).match(/^(?:async)?\s*function\s*(?:\*\s*)?([\w$]+)\s*\(/)?.[1] ?? '<anonymous>')

class Any extends AsymmetricMatcher {
  constructor(sample) {
    if (sample === undefined) {
      throw new TypeError('any() expects to be passed a constructor function. Please pass one or use anything() to match any object.')
    }
    super(sample)
  }
  asymmetricMatch(other) {
    const type = this.sample
    if (boxed.includes(type)) return typeof other === type.name.toLowerCase() || other instanceof type
    if (type === Function) return typeof other === 'function'
    if (type === Object) return typeof other === 'object'
    return other instanceof type
  }
  toString() {
    return 'Any'
  }
  getExpectedType() {
    if ([String, Number, Function, Object, Boolean].includes(this.sample)) return this.sample.name.toLowerCase()
    return nameOf(this.sample)
  }
  toAsymmetricMatcher() {
    return `Any<${nameOf(this.sample)}>`
  }
}

class StringContaining extends AsymmetricMatcher {
  constructor(sample, inverse) {
    if (!is(sample, 'String')) throw new Error('Expected is not a string')
    super(sample, inverse)
  }
  asymmetricMatch(other) {
    return this.answer(is(other, 'String') && other.includes(this.sample))
  }
  toString() {
    return this.named('String', 'Containing')
  }
  getExpectedType() {
    return 'string'
  }
}

class StringMatching extends AsymmetricMatcher {
  constructor(sample, inverse) {
    if (!is(sample, 'String') && !is(sample, 'RegExp')) throw new Error('Expected is not a String or a RegExp')
    super(new RegExp(sample), inverse)
  }
  asymmetricMatch(other) {
    return this.answer(is(other, 'String') && this.sample.test(other))
  }
  toString() {
    return this.named('String', 'Matching')
  }
  getExpectedType() {
    return 'string'
  }
}

/** Own properties and those of every prototype. */
const reaches = (object, key) => !!object && (own(object, key) || reaches(Object.getPrototypeOf(object), key))

class ObjectContaining extends AsymmetricMatcher {
  asymmetricMatch(other, testers) {
    const sample = this.sample
    if (typeof sample !== 'object') throw new TypeError(`You must provide an object to ${this.toString()}, not '${typeof sample}'.`)
    return this.answer(ownKeys(sample).every(key => reaches(other, key) && equals(sample[key], other[key], testers)))
  }
  toString() {
    return this.named('Object', 'Containing')
  }
  getExpectedType() {
    return 'object'
  }
}

class ArrayContaining extends AsymmetricMatcher {
  asymmetricMatch(other, testers) {
    const sample = this.sample
    if (!Array.isArray(sample)) throw new TypeError(`You must provide an array to ${this.toString()}, not '${typeof sample}'.`)
    return this.answer(
      sample.length === 0 || (Array.isArray(other) && sample.every(item => other.some(another => equals(item, another, testers)))),
    )
  }
  toString() {
    return this.named('Array', 'Containing')
  }
  getExpectedType() {
    return 'array'
  }
}

class CloseTo extends AsymmetricMatcher {
  constructor(sample, precision = 2, inverse) {
    if (!is(sample, 'Number')) throw new Error('Expected is not a Number')
    if (!is(precision, 'Number')) throw new Error('Precision is not a Number')
    super(sample, inverse)
    this.precision = precision
  }
  asymmetricMatch(other) {
    if (!is(other, 'Number')) return false
    // Infinity minus Infinity is not a number.
    const endless = other === this.sample && (other === Infinity || other === -Infinity)
    return this.answer(endless || Math.abs(this.sample - other) < 10 ** -this.precision / 2)
  }
  toString() {
    return this.named('Number', 'CloseTo')
  }
  getExpectedType() {
    return 'number'
  }
  toAsymmetricMatcher() {
    return `${this.toString()} ${this.sample} (${this.precision} digit${this.precision === 1 ? '' : 's'})`
  }
}

class SchemaMatching extends AsymmetricMatcher {
  result

  constructor(sample, inverse) {
    const usable = !!sample && ['object', 'function'].includes(typeof sample) && typeof sample['~standard']?.validate === 'function'
    if (!usable) throw new TypeError('SchemaMatching expected to receive a Standard Schema.')
    super(sample, inverse)
  }
  asymmetricMatch(other) {
    const result = this.sample['~standard'].validate(other)
    if (result instanceof Promise) throw new TypeError('Async schema validation is not supported in asymmetric matchers.')
    this.result = result
    return this.answer(!result.issues?.length)
  }
  toString() {
    return this.named('Schema', 'Matching')
  }
  getExpectedType() {
    return 'object'
  }
  toAsymmetricMatcher() {
    if (!this.result?.issues?.length) return this.toString()
    return `${this.toString()} ${stringify(this.result, undefined, { printBasicPrototype: false })}`
  }
}

/** The members of `expect` and of `expect.not`. */
export const matchers = {
  anything: () => new Anything(),
  any: type => new Any(type),
  stringContaining: sample => new StringContaining(sample),
  objectContaining: sample => new ObjectContaining(sample),
  arrayContaining: sample => new ArrayContaining(sample),
  stringMatching: sample => new StringMatching(sample),
  closeTo: (sample, precision) => new CloseTo(sample, precision),
  schemaMatching: sample => new SchemaMatching(sample),
}

export const negated = {
  stringContaining: sample => new StringContaining(sample, true),
  objectContaining: sample => new ObjectContaining(sample, true),
  arrayContaining: sample => new ArrayContaining(sample, true),
  stringMatching: sample => new StringMatching(sample, true),
  closeTo: (sample, precision) => new CloseTo(sample, precision, true),
  schemaMatching: sample => new SchemaMatching(sample, true),
}

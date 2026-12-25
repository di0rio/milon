// Snapshots in `.snap` files, in other files and in the source of a test, written
// as Vitest writes them.

import { existsSync } from 'node:fs'
import { mkdir, readFile, unlink, writeFile } from 'node:fs/promises'
import { dirname, resolve } from 'node:path'
import { equals, iterableEquality, subsetEquality } from './equals.mjs'
import { format, plugins } from './pretty.mjs'

const HEADER = '// Vitest Snapshot v1, https://vitest.dev/guide/snapshot.html'

const { AsymmetricMatcher, DOMCollection, DOMElement, Immutable, ReactElement, ReactTestComponent } = plugins

const MockFunction = {
  test: (value) => value && !!value._isMockFunction,
  serialize(mock, config, indentation, depth, refs, print) {
    const name = mock.getMockName()
    const head = `[MockFunction${name === 'vi.fn()' ? '' : ` ${name}`}]`
    if (!mock.mock.calls.length) return head
    const inner = indentation + config.indent
    const list = (value) => print(value, config, inner, depth, refs)
    return `${head} {${config.spacingOuter}${inner}"calls": ${list(mock.mock.calls)}${config.min ? ', ' : ','}${config.spacingOuter}${inner}"results": ${list(mock.mock.results)}${config.min ? '' : ','}${config.spacingOuter}${indentation}}`
  },
}

const BUILTIN = [ReactTestComponent, ReactElement, DOMElement, DOMCollection, Immutable, AsymmetricMatcher, MockFunction]
let serializers = BUILTIN

export function addSerializer(plugin) {
  serializers = [plugin, ...serializers]
}

export function clearSerializers() {
  serializers = BUILTIN
}

const normalizeNewlines = (text) => text.replace(/\r\n|\r/g, '\n')

export function serialize(value, options) {
  return normalizeNewlines(format(value, { escapeRegex: true, indent: 2, plugins: serializers, printFunctionName: false, ...options }))
}

// Multiline snapshots start and end on their own line.
const wrap = (text) => text.includes('\n') ? `\n${text}\n` : text
const unwrap = (text) => text.length > 2 && text.startsWith('\n') && text.endsWith('\n') ? text.slice(1, -1) : text

// The order of `natural-compare`, which decides the order of a `.snap` file:
// punctuation, digits as numbers, upper case, then lower case.
function weight(text, at) {
  const code = text.charCodeAt(at) || 0
  if (code < 45 || code > 127) return code
  if (code < 46) return 65
  if (code < 48) return code - 1
  if (code < 58) return code + 18
  if (code < 65) return code - 11
  if (code < 91) return code + 11
  if (code < 97) return code - 37
  if (code < 123) return code + 5
  return code - 63
}

function naturalCompare(a, b) {
  let i = 0
  let j = 0
  const isDigit = (value) => value > 65 && value < 76
  // A leading zero is compared as a character.
  const startsNumber = (value) => value > 66 && value < 76
  while (a !== b) {
    let x = weight(a, i++)
    let y = weight(b, j++)
    if (startsNumber(x) && startsNumber(y)) {
      const aStart = i - 1
      const bStart = j - 1
      while (isDigit(weight(a, i))) i++
      while (isDigit(weight(b, j))) j++
      x = Number(a.slice(aStart, i))
      y = Number(b.slice(bStart, j))
    }
    if (x !== y) return x < y ? -1 : 1
    if (!y) break
  }
  return 0
}

const backtick = (text) => `\`${text.replace(/`|\\|\$\{/g, '\\$&').replace(/\r/g, '\\r')}\``

async function read(path) {
  return existsSync(path) ? readFile(path, 'utf-8') : null
}

async function write(path, content) {
  await mkdir(dirname(path), { recursive: true })
  await writeFile(path, content, 'utf-8')
}

function parse(path, content) {
  const data = Object.create(null)
  try {
    new Function('exports', content)(data)
  } catch (cause) {
    throw new Error(`Invalid snapshot file, please manually fix or delete it: ${path}`, { cause })
  }
  return data
}

let locate = () => null

// The code that runs is compiled, so only the caller can read a stack.
export function setLocator(fn) {
  locate = fn
}

const samePlace = (a, b) => a.file === b.file && a.line === b.line && a.column === b.column

export class SnapshotFile {
  static async open({ snapshotPath, ...options }) {
    const content = await read(snapshotPath)
    return new SnapshotFile({ snapshotPath, ...options }, content === null ? null : parse(snapshotPath, content))
  }

  constructor({ testPath, snapshotPath, update, format, expand, major }, data) {
    this.testPath = testPath
    this.major = major
    this.snapshotPath = snapshotPath
    this.update = update
    this.expand = expand || false
    this.format = { printBasicPrototype: false, escapeString: false, maxOutputLength: 2 ** 27, ...format }
    this.exists = data !== null
    this.initial = { ...data }
    this.data = { ...data }
    this.unchecked = new Set(Object.keys(this.data))
    this.dirty = false
    this.counters = new Map()
    // One entry for each thing that happened, so that a retry can take it back.
    this.taken = []
    this.results = []
    this.inline = []
    this.places = []
    this.raw = []
  }

  #next(testName) {
    const count = (this.counters.get(testName) ?? 0) + 1
    return { count, key: `${testName} ${count}` }
  }

  // Counts a snapshot of this test, and remembers that its key is in use.
  check(testName, id = testName, keepUnchecked = false, key) {
    const next = this.#next(testName)
    this.counters.set(testName, next.count)
    key ||= next.key
    this.taken.push({ testName, id, key })
    if (!keepUnchecked) this.unchecked.delete(key)
    return { count: next.count, key }
  }

  match({ testName, testId = testName, received, key, inline, error, isInline, rawSnapshot, assertionName = 'toMatchInlineSnapshot' }) {
    const expectedKey = key || this.#next(testName).key
    // An inline snapshot leaves the one in the file to be removed by `--update`.
    const checked = this.check(testName, testId, isInline && this.data[expectedKey] !== undefined, key)
    key = checked.key
    let serialized = rawSnapshot && typeof received === 'string' ? received : serialize(received, this.format)
    if (!rawSnapshot) serialized = wrap(serialized)
    let expected = isInline ? inline : this.data[key]
    if (rawSnapshot) {
      expected = rawSnapshot.content
      // A file checked out with CRLF still matches.
      if (expected && /\r\n/.test(expected) && !/\r\n/.test(serialized)) expected = normalizeNewlines(expected)
    } else expected = expected?.trim()
    const pass = expected === (rawSnapshot ? serialized : serialized.trim())
    const found = expected !== undefined
    const persisted = isInline || this.exists || (rawSnapshot && rawSnapshot.content != null)
    // Saving reads strings back, so keep the fresh one to write its escapes right.
    if (pass && !isInline && !rawSnapshot) this.data[key] = serialized
    const place = isInline ? this.#place(testId, serialized, assertionName, error) : null

    const result = { pass: true, actual: '', expected: '', count: checked.count, key }
    const writes = this.update === 'all' || this.update === 'new'
    let kind = 'matched'
    if ((found && this.update === 'all') || ((!found || !persisted) && writes)) {
      if (this.update !== 'all' || !pass) {
        kind = this.update === 'all' && found ? 'updated' : 'added'
        this.#add(testId, key, serialized, place, rawSnapshot, assertionName)
      }
    } else if (!pass) {
      kind = 'unmatched'
      result.pass = false
      result.actual = rawSnapshot ? serialized : unwrap(serialized).trim()
      result.expected = expected === undefined || rawSnapshot ? expected : unwrap(expected).trim()
    }
    this.results.push({ testName, id: testId, kind })
    return result
  }

  #place(id, snapshot, assertionName, error) {
    const place = locate((error || capture()).stack)
    if (!place) throw new Error('Couldn\'t infer stack frame for inline snapshot.')
    const before = this.places.filter((other) => samePlace(other, place))
    if (before.length) {
      // Only one snapshot can be written in one place.
      this.inline = this.inline.filter((other) => !samePlace(other, place))
      const different = before.find((other) => other.snapshot !== snapshot)
      if (different) {
        throw Object.assign(new Error(`${assertionName} with different snapshots cannot be called at the same location`), { actual: snapshot, expected: different.snapshot })
      }
    }
    this.places.push({ ...place, id, snapshot })
    return place
  }

  #add(id, key, snapshot, place, rawSnapshot, assertionName) {
    this.dirty = true
    if (place) this.inline.push({ ...place, id, snapshot, assertionName })
    else if (rawSnapshot) this.raw.push({ id, file: rawSnapshot.file, snapshot })
    else this.data[key] = snapshot
  }

  // A test that does not run keeps its snapshots.
  skip(testName) {
    for (const key of this.unchecked) {
      if (key.startsWith(testName) && /^ \d+$|^ > /.test(key.slice(testName.length))) this.unchecked.delete(key)
    }
  }

  clear(testName, id) {
    const mine = (entry) => entry.testName === testName && (id === undefined || entry.id === id)
    const ids = new Set([id ?? testName])
    for (const entry of this.taken.filter(mine)) {
      ids.add(entry.id)
      const name = entry.key.replace(/ \d+$/, '')
      const count = this.counters.get(name)
      if (!(count > 0)) continue
      if (entry.key in this.initial) this.data[entry.key] = this.initial[entry.key]
      else delete this.data[entry.key]
      this.counters.set(name, count - 1)
    }
    this.taken = this.taken.filter((entry) => !mine(entry))
    this.results = this.results.filter((entry) => !mine(entry))
    const other = (entry) => !ids.has(entry.id)
    this.inline = this.inline.filter(other)
    this.places = this.places.filter(other)
    this.raw = this.raw.filter(other)
  }

  async save() {
    const uncheckedKeys = [...this.unchecked]
    if (this.update === 'all' && this.unchecked.size) {
      this.dirty = true
      for (const key of this.unchecked) delete this.data[key]
      this.unchecked.clear()
    }
    const external = Object.keys(this.data).length > 0
    let fileDeleted = false
    if ((this.dirty || this.unchecked.size) && (external || this.inline.length || this.raw.length)) {
      if (external) {
        await this.#writeFile()
        this.exists = true
      }
      await saveInline(this.inline)
      for (const { file, snapshot } of this.raw) await write(file, snapshot)
    } else if (!external && this.exists) {
      if (this.update === 'all') {
        if (existsSync(this.snapshotPath)) await unlink(this.snapshotPath)
        this.exists = false
      }
      fileDeleted = true
    }
    const total = (kind) => this.results.filter((result) => result.kind === kind).length
    return {
      filepath: this.testPath,
      added: total('added'),
      fileDeleted,
      matched: total('matched'),
      unchecked: fileDeleted ? 0 : uncheckedKeys.length,
      uncheckedKeys,
      unmatched: total('unmatched'),
      updated: total('updated'),
    }
  }

  async #writeFile() {
    const blocks = Object.keys(this.data).sort(naturalCompare).map((key) => `exports[${backtick(key)}] = ${backtick(normalizeNewlines(this.data[key]))};`)
    const content = `${HEADER}\n\n${blocks.join('\n\n')}\n`
    if (await read(this.snapshotPath) !== content) await write(this.snapshotPath, content)
  }
}

// Deep enough to reach the test through the frames of the assertion.
function capture() {
  const limit = Error.stackTraceLimit
  Error.stackTraceLimit = 50
  const error = new Error('snapshot')
  Error.stackTraceLimit = limit
  return error
}

// Inline snapshots: find the call in the source and rewrite its argument.

// After these, a `/` starts a regular expression and not a division.
const BEFORE_REGEX = /(?:^|[(,=:[!&|?{};+\-*%<>~^]|\b(?:return|typeof|case|in|of|new|delete|void|throw|yield|await))\s*$/

// The end of the string, template, comment or regex that starts at `at`, or `at`.
function skip(code, at) {
  const char = code[at]
  const next = code[at + 1]
  if (char === '/' && next === '/') {
    const end = code.indexOf('\n', at)
    return end === -1 ? code.length : end
  }
  if (char === '/' && next === '*') {
    const end = code.indexOf('*/', at + 2)
    return end === -1 ? code.length : end + 2
  }
  if (char === '\'' || char === '"' || char === '`') {
    for (let i = at + 1; i < code.length; i++) {
      if (code[i] === '\\') i++
      else if (code[i] === char) return i + 1
      else if (char === '`' && code[i] === '$' && code[i + 1] === '{') i = closing(code, i + 1)
    }
    return code.length
  }
  if (char === '/' && BEFORE_REGEX.test(code.slice(Math.max(0, at - 12), at))) {
    let inClass = false
    for (let i = at + 1; i < code.length && code[i] !== '\n'; i++) {
      if (code[i] === '\\') i++
      else if (code[i] === '[') inClass = true
      else if (code[i] === ']') inClass = false
      else if (code[i] === '/' && !inClass) return i + 1
    }
  }
  return at
}

// The index of the bracket that closes the one at `open`.
function closing(code, open) {
  let depth = 0
  for (let i = open; i < code.length; i++) {
    const end = skip(code, i)
    if (end !== i) i = end - 1
    else if ('([{'.includes(code[i])) depth++
    else if (')]}'.includes(code[i]) && --depth === 0) return i
  }
  return code.length
}

// The first index at or after `at` that is not a space or a comment.
function skipSpace(code, at) {
  for (;;) {
    if (/\s/.test(code[at] ?? '')) at++
    else if (code[at] === '/' && (code[at + 1] === '/' || code[at + 1] === '*')) at = skip(code, at)
    else return at
  }
}

function template(snapshot, code, at) {
  const indent = code.slice(code.lastIndexOf('\n', at) + 1).match(/^[^\S\r\n]*/)[0]
  const inner = indent.includes('\t') ? `${indent}\t` : `${indent}  `
  const lines = snapshot.trim().replace(/\\/g, '\\\\').split('\n')
  const text = lines.length <= 1 ? lines[0] : `\n${lines.map((line) => line && inner + line).join('\n')}\n${indent}`
  return `\`${text.replace(/`/g, '\\`').replace(/\$\{/g, '\\${')}\``
}

// The edit `[start, end, text]` of one call, or `null` when it cannot be written.
function edit(code, { line, column, snapshot, assertionName }) {
  let offset = 0
  for (let i = 1; i < line; i++) offset = code.indexOf('\n', offset) + 1
  offset += column - 1
  const name = assertionName.replace(/[$]/g, '\\$&')
  const call = new RegExp(`(?<![\\w$])${name}(?![\\w$])`, 'g')
  call.lastIndex = Math.max(0, offset - assertionName.length)
  const match = call.exec(code)
  if (!match) return null
  const open = skipSpace(code, match.index + assertionName.length)
  if (code[open] !== '(') return null
  const text = template(snapshot, code, match.index)
  let at = skipSpace(code, open + 1)
  if (code[at] === ')') return [at, at, text]
  if (code[at] === '{') {
    // Properties stay, and the snapshot comes after them.
    const after = closing(code, at) + 1
    const end = closing(code, open)
    return skipSpace(code, after) === end ? [end, end, `, ${text}`] : [after, end, `, ${text}`]
  }
  // A tag such as `html` stays in front of its template.
  at += code.slice(at).match(/^[\w$]*/)[0].length
  return '\'"`'.includes(code[at]) ? [at, skip(code, at), text] : null
}

async function saveInline(snapshots) {
  for (const file of new Set(snapshots.map((snapshot) => snapshot.file))) {
    const code = await read(file)
    if (code === null) throw new Error(`cannot read ${file} when saving inline snapshot`)
    const edits = snapshots.filter((snapshot) => snapshot.file === file).map((snapshot) => edit(code, snapshot)).filter(Boolean)
    // From the end, so that the earlier places stay right.
    let result = code
    for (const [start, end, text] of edits.sort((a, b) => b[0] - a[0])) result = result.slice(0, start) + text + result.slice(end)
    if (result !== code) await write(file, result)
  }
}

// The matchers.

// The indentation that an inline snapshot has in the source is not part of it.
function stripIndentation(snapshot) {
  const indent = snapshot.match(/^([^\S\n]*)\S/m)?.[1]
  const lines = snapshot.split('\n')
  if (!indent || lines.length <= 2 || lines[0].trim() || lines.at(-1).trim()) return snapshot
  const body = lines.slice(1, -1)
  if (body.some((line) => line !== '' && !line.startsWith(indent))) return snapshot
  return [lines[0], ...body.map((line) => line.slice(indent.length)), ''].join('\n')
}

// Objects merge, and the matchers of the properties take the place of values.
function withProperties(target, source) {
  if (Array.isArray(target) && Array.isArray(source)) return mergeArrays(target, source)
  const isObject = (value) => value != null && typeof value === 'object' && !Array.isArray(value)
  if (!isObject(target) || !isObject(source)) return target
  const result = { ...target }
  for (const [key, value] of Object.entries(source)) {
    if (isObject(value) && !value.$$typeof) result[key] = key in target ? withProperties(target[key], value) : value
    else result[key] = Array.isArray(value) ? mergeArrays(target[key], value) : value
  }
  return result
}

function mergeArrays(target = [], source = []) {
  const result = Array.from(target)
  source.forEach((value, i) => {
    if (Array.isArray(target[i])) result[i] = mergeArrays(target[i], value)
    else if (result[i] != null && typeof result[i] === 'object') result[i] = withProperties(target[i], value)
    else result[i] = value
  })
  return result
}

const inlineKinds = /InlineSnapshot$/
const throwingKinds = /^toThrowErrorMatching/

function normalize(kind, args) {
  if (kind === 'toMatchFileSnapshot') return { file: args[0], hint: args[1] }
  if (!inlineKinds.test(kind)) {
    return typeof args[0] === 'string' ? { hint: args[0] } : { properties: args[0], hint: args[1] }
  }
  // `toThrowErrorMatchingInlineSnapshot` takes no properties.
  const [first, second, third] = throwingKinds.test(kind) ? [undefined, ...args] : args
  if (typeof first === 'string') return { inline: stripIndentation(first), hint: second }
  return { properties: first, inline: second ? stripIndentation(second) : undefined, hint: third }
}

function testOf({ test }, kind) {
  if (!test) throw new Error(`'${kind}' cannot be used without test context`)
  if (test.fails && !(test.file?.snapshots?.major < 5)) {
    // The runner looks for the second name, because `test.fails` must not hide this one.
    throw Object.assign(new Error(`'${kind}' cannot be used with 'test.fails'`), { name: 'TestSyntaxError', __vitest_test_syntax_error__: true })
  }
  if (!test.file?.snapshots) throw new Error('Snapshot cannot be used outside of test')
  return test
}

const mismatch = (key, actual, expected) => ({ pass: false, message: () => `Snapshot \`${key}\` mismatched`, actual, expected })

// `name` is the call in the source, which differs from `kind` for custom matchers.
function compare(context, kind, args, name = kind) {
  if (context.isNot) throw new Error(`${name} cannot be used with "not"`)
  const { properties, inline, hint } = normalize(kind, args)
  const test = testOf(context, name)
  const file = test.file.snapshots
  const testName = hint ? `${test.fullTestName} > ${hint}` : test.fullTestName
  const testId = test.id ?? testName
  let { received } = context
  if (typeof properties === 'object') {
    let pass
    try {
      if (typeof received !== 'object' || !received) throw new Error('Received value must be an object when the matcher has properties')
      pass = equals(received, properties, [iterableEquality, subsetEquality])
    } catch (error) {
      file.check(testName, testId)
      throw error
    }
    if (!pass) {
      file.check(testName, testId)
      return { pass: false, message: () => 'Snapshot properties mismatched', actual: received, expected: properties }
    }
    received = withProperties(received, properties)
  }
  const result = file.match({ testName, testId, received, inline, isInline: inlineKinds.test(kind), error: context.error, assertionName: name })
  return result.pass ? result : mismatch(result.key, result.actual, result.expected)
}

async function compareFile(context, kind, args) {
  const { file: path, hint } = normalize('toMatchFileSnapshot', args)
  const test = testOf(context, kind)
  const file = test.file.snapshots
  const target = resolve(dirname(file.testPath), path).replaceAll('\\', '/')
  const content = await read(target)
  if (resolve(target) === resolve(file.snapshotPath)) throw new Error(`File snapshot cannot use the same path as the test snapshot file: ${target}`)
  const testName = hint ? `${test.fullTestName} > ${hint}` : test.fullTestName
  const result = file.match({ testName, testId: test.id ?? testName, received: context.received, rawSnapshot: { file: target, content: content ?? undefined } })
  return result.pass ? result : mismatch(result.key, result.actual, result.expected)
}

// The value of a `toThrowErrorMatching*`: what the function throws.
function thrown(received, promise) {
  if (typeof received !== 'function') {
    if (!promise) throw new Error(`expected must be a function, received ${typeof received}`)
    return received
  }
  try {
    received()
  } catch (error) {
    return error
  }
  throw new Error('snapshot function didn\'t throw')
}

function fail(context, result) {
  if (result.pass) return
  const file = context.test.file.snapshots
  const message = (context.message ? `${context.message}: ` : '') + result.message()
  throw Object.assign(new Error(message), { actual: result.actual, expected: result.expected, diffOptions: { expand: file.expand } })
}

export function matchSnapshot(context, kind, args) {
  if (context.isNot) throw new Error(`${kind} cannot be used with "not"`)
  if (kind === 'toMatchFileSnapshot') return compareFile(context, kind, args).then((result) => fail(context, result))
  if (throwingKinds.test(kind)) context = { ...context, received: thrown(context.received, context.promise) }
  fail(context, compare(context, kind, args))
}

// For matchers of `expect.extend`, which get the result and do not throw.
function contextOf(state, received) {
  const flags = state.assertion.__flags
  return { test: flags['vitest-test'], isNot: flags.negate, promise: flags.promise, error: flags.error, received, name: flags._name }
}

const unsupported = (name) => () => {
  throw new Error(`${name} is not supported by milon`)
}

export const Snapshots = {
  toMatchSnapshot(received, ...args) {
    const context = contextOf(this, received)
    return compare(context, 'toMatchSnapshot', args, context.name)
  },
  toMatchInlineSnapshot(received, ...args) {
    const context = contextOf(this, received)
    return compare(context, 'toMatchInlineSnapshot', args, context.name)
  },
  toMatchFileSnapshot(received, ...args) {
    const context = contextOf(this, received)
    return compareFile(context, context.name ?? 'toMatchFileSnapshot', args)
  },
  toMatchDomainSnapshot: unsupported('toMatchDomainSnapshot'),
  toMatchDomainInlineSnapshot: unsupported('toMatchDomainInlineSnapshot'),
}

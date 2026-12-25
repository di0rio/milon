// The diff of a failed assertion, as the text that Vitest puts in `error.diff`,
// without colours.

import { createDOMElementFilter, format, plugins } from './pretty.mjs'

const { AsymmetricMatcher, DOMCollection, DOMElement, Immutable, ReactElement, ReactTestComponent } = plugins

const DELETE = -1
const INSERT = 1
const EQUAL = 0

const MARKUP = [ReactTestComponent, ReactElement, DOMElement, DOMCollection, Immutable, AsymmetricMatcher]

export function stringify(value, maxDepth = 10, { maxLength, filterNode, ...options } = {}) {
  const limit = maxLength ?? 1e4
  const filter = typeof filterNode === 'string' ? selectorFilter(filterNode) : filterNode
  const list = filter ? MARKUP.map((plugin) => plugin === DOMElement ? createDOMElementFilter(filter) : plugin) : MARKUP
  const config = { maxDepth, escapeString: false, plugins: list, ...options }
  let result
  try {
    result = format(value, config)
  } catch {
    result = format(value, { callToJSON: false, ...config })
  }
  // Try again less deep while the text is too long.
  if (result.length < limit || !(maxDepth > 1)) return result
  return stringify(value, Math.floor(Math.min(maxDepth, Number.MAX_SAFE_INTEGER) / 2), { maxLength, filterNode, ...options })
}

function selectorFilter(selector) {
  return (node) => {
    if (node.nodeType === 8) return false
    if (node.nodeType !== 1 || !node.matches) return true
    try {
      return !node.matches(selector)
    } catch {
      return true
    }
  }
}

// Myers, in linear space: `found` gets each run of common items, in order.
function commonRuns(aLength, bLength, same, found) {
  const size = aLength + bLength + 3
  const forward = new Int32Array(size * 2)
  const backward = new Int32Array(size * 2)

  // The regions here have nothing in common at either end.
  function divide(aStart, aEnd, bStart, bEnd, swapped) {
    const aSize = aEnd - aStart
    const bSize = bEnd - bStart
    // The shorter side is x, and equal sides stay as they were. This decides between equal answers.
    if (swapped ? aSize < bSize : bSize < aSize) swapped = !swapped
    const n = swapped ? bSize : aSize
    const m = swapped ? aSize : bSize
    const equal = swapped ? (x, y) => same(aStart + y, bStart + x) : (x, y) => same(aStart + x, bStart + y)
    const [first, second] = middle(n, m, equal)
    // Each run is `[x, y, length]`: at most one before the change and one after it.
    const inner = (x, y, u, v) => {
      if (x >= u || y >= v) return
      if (swapped) divide(aStart + y, aStart + v, bStart + x, bStart + u, swapped)
      else divide(aStart + x, aStart + u, bStart + y, bStart + v, swapped)
    }
    const emit = ([x, y, length]) => {
      if (!length) return
      if (swapped) found(length, aStart + y, bStart + x)
      else found(length, aStart + x, bStart + y)
    }
    inner(0, 0, first[0], first[1])
    emit(first)
    emit(second)
    inner(second[0] + second[2], second[1] + second[2], n, m)
  }

  // Walks a shortest edit path from both ends until the two walks meet, and
  // returns the two runs of common items around the change where they do.
  function middle(n, m, equal) {
    const delta = n - m
    const odd = delta % 2 !== 0
    const zero = size
    forward[zero + 1] = 0
    backward[zero + 1] = 0
    // The walk from the end counts x and y backwards.
    const reversed = (x, y) => equal(n - x - 1, m - y - 1)
    // Diagonals that left the graph on the right are not walked again.
    let forwardMax = n
    let backwardMax = n
    for (let d = 0; d <= Math.ceil((n + m) / 2); d++) {
      for (let k = -d, index = 0; k <= d && index <= forwardMax; k += 2, index++) {
        const down = k === -d || (k !== d && forward[zero + k - 1] < forward[zero + k + 1])
        const from = down ? k + 1 : k - 1
        const previous = forward[zero + from]
        let x = down ? previous : previous + 1
        if (x > n) {
          forwardMax = index - 1
          break
        }
        const startX = x
        while (x < n && x - k < m && equal(x, x - k)) x++
        forward[zero + k] = x
        const other = delta - k
        if (odd && other >= -(d - 1) && other <= d - 1 && (d - 1 + other) / 2 <= backwardMax && x + backward[zero + other] >= n) {
          const y = previous - from
          let length = 0
          while (length < previous && length < y && equal(previous - length - 1, y - length - 1)) length++
          return [[previous - length, y - length, length], [startX, startX - k, x - startX]]
        }
      }
      for (let k = -d, index = 0; k <= d && index <= backwardMax; k += 2, index++) {
        const down = k === -d || (k !== d && backward[zero + k - 1] < backward[zero + k + 1])
        const from = down ? k + 1 : k - 1
        const previous = backward[zero + from]
        let x = down ? previous : previous + 1
        if (x > n) {
          backwardMax = index - 1
          break
        }
        const startX = x
        while (x < n && x - k < m && reversed(x, x - k)) x++
        backward[zero + k] = x
        const other = delta - k
        if (!odd && other >= -d && other <= d && (d + other) / 2 <= forwardMax && x + forward[zero + other] >= n) {
          const y = previous - from
          let length = 0
          while (length < previous && length < y && reversed(previous - length - 1, y - length - 1)) length++
          return [[n - x, m - (x - k), x - startX], [n - previous, m - y, length]]
        }
      }
    }
    throw new Error('diff: no middle found')
  }

  let prefix = 0
  while (prefix < aLength && prefix < bLength && same(prefix, prefix)) prefix++
  if (prefix) found(prefix, 0, 0)
  let suffix = 0
  while (aLength - suffix > prefix && bLength - suffix > prefix && same(aLength - suffix - 1, bLength - suffix - 1)) suffix++
  if (prefix < aLength - suffix && prefix < bLength - suffix) divide(prefix, aLength - suffix, prefix, bLength - suffix, false)
  if (suffix) found(suffix, aLength - suffix, bLength - suffix)
}

// `[operation, text]` for two lists of lines, or two strings when `join` cuts them.
function operations(a, b, aLength, bLength, join) {
  const result = []
  let aIndex = 0
  let bIndex = 0
  const changes = (aEnd, bEnd) => {
    if (join) {
      if (aIndex < aEnd) result.push([DELETE, a.slice(aIndex, aEnd)])
      if (bIndex < bEnd) result.push([INSERT, b.slice(bIndex, bEnd)])
    } else {
      for (let i = aIndex; i < aEnd; i++) result.push([DELETE, a[i]])
      for (let i = bIndex; i < bEnd; i++) result.push([INSERT, b[i]])
    }
  }
  let run = null
  // Runs that touch are one run.
  const flush = () => {
    if (!run) return
    const [length, aStart, bStart] = run
    changes(aStart, bStart)
    if (join) result.push([EQUAL, b.slice(bStart, bStart + length)])
    else for (let i = 0; i < length; i++) result.push([EQUAL, b[bStart + i]])
    aIndex = aStart + length
    bIndex = bStart + length
  }
  commonRuns(aLength, bLength, (i, j) => a[i] === b[j], (length, aStart, bStart) => {
    if (run && run[1] + run[0] === aStart && run[2] + run[0] === bStart) run[0] += length
    else {
      flush()
      run = [length, aStart, bStart]
    }
  })
  flush()
  // Vitest does not cut the last change of two truncated strings, so neither do we.
  if (join) {
    if (aIndex !== aLength) result.push([DELETE, a.slice(aIndex)])
    if (bIndex !== bLength) result.push([INSERT, b.slice(bIndex)])
  } else changes(aLength, bLength)
  return result
}

// The clean-up of diff-match-patch, which moves changes to where people see them.

function prefixLength(a, b) {
  let length = 0
  while (length < a.length && length < b.length && a[length] === b[length]) length++
  return length
}

function suffixLength(a, b) {
  let length = 0
  while (length < a.length && length < b.length && a[a.length - 1 - length] === b[b.length - 1 - length]) length++
  return length
}

// How much of the end of `a` is the start of `b`.
function overlapLength(a, b) {
  let length = Math.min(a.length, b.length)
  const tail = a.slice(a.length - length)
  const head = b.slice(0, length)
  if (!length || tail === head) return length
  let best = 0
  for (let size = 1; ;) {
    const found = head.indexOf(tail.slice(length - size))
    if (found === -1) return best
    size += found
    if (found === 0 || tail.slice(length - size) === head.slice(0, size)) best = size++
  }
}

// Joins neighbours of one kind, and moves what both sides share out of a change.
function merge(diffs) {
  diffs.push([EQUAL, ''])
  let pointer = 0
  let deletes = 0
  let inserts = 0
  let deleted = ''
  let inserted = ''
  while (pointer < diffs.length) {
    const [operation, text] = diffs[pointer]
    if (operation === INSERT) {
      inserts++
      inserted += text
      pointer++
      continue
    }
    if (operation === DELETE) {
      deletes++
      deleted += text
      pointer++
      continue
    }
    const count = deletes + inserts
    if (count > 1) {
      if (deletes && inserts) {
        let length = prefixLength(inserted, deleted)
        if (length) {
          const before = pointer - count - 1
          if (before >= 0 && diffs[before][0] === EQUAL) diffs[before][1] += inserted.slice(0, length)
          else {
            diffs.unshift([EQUAL, inserted.slice(0, length)])
            pointer++
          }
          inserted = inserted.slice(length)
          deleted = deleted.slice(length)
        }
        length = suffixLength(inserted, deleted)
        if (length) {
          diffs[pointer][1] = inserted.slice(inserted.length - length) + diffs[pointer][1]
          inserted = inserted.slice(0, -length)
          deleted = deleted.slice(0, -length)
        }
      }
      const joined = []
      if (deleted) joined.push([DELETE, deleted])
      if (inserted) joined.push([INSERT, inserted])
      pointer -= count
      diffs.splice(pointer, count, ...joined)
      pointer += joined.length + 1
    } else if (pointer && diffs[pointer - 1][0] === EQUAL) {
      diffs[pointer - 1][1] += text
      diffs.splice(pointer, 1)
    } else pointer++
    deletes = inserts = 0
    deleted = inserted = ''
  }
  if (diffs.at(-1)[1] === '') diffs.pop()
  // A change between two equal parts can swallow one of them.
  let changed = false
  for (let i = 1; i < diffs.length - 1; i++) {
    const before = diffs[i - 1]
    const after = diffs[i + 1]
    if (before[0] !== EQUAL || after[0] !== EQUAL) continue
    const edit = diffs[i][1]
    if (edit.endsWith(before[1])) {
      diffs[i][1] = before[1] + edit.slice(0, edit.length - before[1].length)
      after[1] = before[1] + after[1]
      diffs.splice(i - 1, 1)
      changed = true
    } else if (edit.startsWith(after[1])) {
      before[1] += after[1]
      diffs[i][1] = edit.slice(after[1].length) + after[1]
      diffs.splice(i + 1, 1)
      changed = true
    }
  }
  if (changed) merge(diffs)
}

// How good a place between two texts is for the edge of a change.
function score(one, two) {
  if (!one || !two) return 6
  const last = one[one.length - 1]
  const first = two[0]
  const symbol1 = /[^a-z0-9]/i.test(last)
  const symbol2 = /[^a-z0-9]/i.test(first)
  const space1 = symbol1 && /\s/.test(last)
  const space2 = symbol2 && /\s/.test(first)
  const break1 = space1 && /[\r\n]/.test(last)
  const break2 = space2 && /[\r\n]/.test(first)
  if ((break1 && /\n\r?\n$/.test(one)) || (break2 && /^\r?\n\r?\n/.test(two))) return 5
  if (break1 || break2) return 4
  if (symbol1 && !space1 && space2) return 3
  if (space1 || space2) return 2
  return symbol1 || symbol2 ? 1 : 0
}

function slideToWords(diffs) {
  for (let i = 1; i < diffs.length - 1; i++) {
    if (diffs[i - 1][0] !== EQUAL || diffs[i + 1][0] !== EQUAL) continue
    let before = diffs[i - 1][1]
    let edit = diffs[i][1]
    let after = diffs[i + 1][1]
    // As far left as it goes, then step right and keep the best place.
    const shared = suffixLength(before, edit)
    if (shared) {
      const common = edit.slice(edit.length - shared)
      before = before.slice(0, before.length - shared)
      edit = common + edit.slice(0, edit.length - shared)
      after = common + after
    }
    let best = [before, edit, after]
    let bestScore = score(before, edit) + score(edit, after)
    while (edit[0] === after[0]) {
      before += edit[0]
      edit = edit.slice(1) + after[0]
      after = after.slice(1)
      const next = score(before, edit) + score(edit, after)
      if (next >= bestScore) {
        bestScore = next
        best = [before, edit, after]
      }
    }
    if (diffs[i - 1][1] === best[0]) continue
    diffs[i][1] = best[1]
    if (best[2]) diffs[i + 1][1] = best[2]
    else diffs.splice(i + 1, 1)
    if (best[0]) diffs[i - 1][1] = best[0]
    else diffs.splice(--i, 1)
  }
}

function cleanup(diffs) {
  // An equal part shorter than the changes around it is only noise.
  const equalities = []
  let previous = [0, 0]
  let current = [0, 0]
  let last = null
  let changed = false
  for (let pointer = 0; pointer < diffs.length; pointer++) {
    const [operation, text] = diffs[pointer]
    if (operation === EQUAL) {
      equalities.push(pointer)
      previous = current
      current = [0, 0]
      last = text
      continue
    }
    current[operation === INSERT ? 0 : 1] += text.length
    if (last && last.length <= Math.max(...previous) && last.length <= Math.max(...current)) {
      const at = equalities.at(-1)
      diffs.splice(at, 1, [DELETE, last], [INSERT, last])
      // The equality before this one has to be looked at again.
      equalities.length = Math.max(equalities.length - 2, 0)
      pointer = equalities.length ? equalities.at(-1) : -1
      previous = [0, 0]
      current = [0, 0]
      last = null
      changed = true
    }
  }
  if (changed) merge(diffs)
  slideToWords(diffs)
  // What ends a deletion and starts the next insertion is common after all.
  for (let i = 1; i < diffs.length; i++) {
    if (diffs[i - 1][0] !== DELETE || diffs[i][0] !== INSERT) continue
    const deleted = diffs[i - 1][1]
    const inserted = diffs[i][1]
    const forward = overlapLength(deleted, inserted)
    const backward = overlapLength(inserted, deleted)
    const big = (length) => length >= deleted.length / 2 || length >= inserted.length / 2
    if (forward >= backward ? big(forward) : big(backward)) {
      const parts = forward >= backward
        ? [[DELETE, deleted.slice(0, deleted.length - forward)], [EQUAL, inserted.slice(0, forward)], [INSERT, inserted.slice(forward)]]
        : [[INSERT, inserted.slice(0, inserted.length - backward)], [EQUAL, deleted.slice(0, backward)], [DELETE, deleted.slice(backward)]]
      diffs.splice(i - 1, 2, ...parts)
      i++
    }
    i++
  }
}

// Turns a diff of characters into a diff of lines.
function alignLines(diffs) {
  const lines = []
  // The change lines that are not out yet, and the open one of each side.
  const sides = [{ operation: DELETE, open: null, done: [] }, { operation: INSERT, open: null, done: [] }]
  const [deletes, inserts] = sides
  const close = (side) => {
    side.done.push([side.operation, side.open ?? ''])
    side.open = null
  }
  const flush = () => {
    for (const side of sides) {
      if (side.open !== null) close(side)
      lines.push(...side.done.splice(0))
    }
  }
  const toBoth = (text) => {
    for (const side of sides) side.open = (side.open ?? '') + text
  }
  for (const [operation, text] of diffs) {
    const parts = text.split('\n')
    const last = parts.length - 1
    if (operation !== EQUAL) {
      const side = operation === DELETE ? deletes : inserts
      for (let i = 0; i < last; i++) {
        side.open = (side.open ?? '') + parts[i]
        close(side)
      }
      if (parts[last] || !last) side.open = (side.open ?? '') + parts[last]
      continue
    }
    if (!last) {
      toBoth(text)
      continue
    }
    if (deletes.open === null && inserts.open === null) {
      flush()
      lines.push([EQUAL, parts[0]])
    } else {
      toBoth(parts[0])
      flush()
    }
    for (let i = 1; i < last; i++) lines.push([EQUAL, parts[i]])
    if (parts[last]) toBoth(parts[last])
  }
  flush()
  return lines
}

function settings(options = {}) {
  const context = options.contextLines
  return {
    aAnnotation: 'Expected',
    aIndicator: '-',
    bAnnotation: 'Received',
    bIndicator: '+',
    commonIndicator: ' ',
    emptyFirstOrLastLinePlaceholder: '',
    truncateAnnotation: '... Diff result is truncated',
    printBasicPrototype: false,
    ...options,
    compareKeys: typeof options.compareKeys === 'function' ? options.compareKeys : undefined,
    contextLines: Number.isSafeInteger(context) && context >= 0 ? context : 5,
  }
}

// The lines to show: all of them, or each change with its context and `@@` marks.
function hunks(diffs, context) {
  const keep = diffs.map(([operation]) => operation !== EQUAL)
  for (let i = 0; i < diffs.length; i++) {
    if (diffs[i][0] === EQUAL) continue
    for (let j = Math.max(0, i - context); j <= Math.min(diffs.length - 1, i + context); j++) keep[j] = true
  }
  // With no change at all, the start stays.
  if (diffs.every(([operation]) => operation === EQUAL)) keep.fill(true, Math.max(0, diffs.length - context))
  if (keep.every(Boolean)) return diffs
  const result = []
  let a = 0
  let b = 0
  let hunk = null
  const end = () => {
    if (hunk) result[hunk.at] = [null, `@@ -${hunk.a + 1},${a - hunk.a} +${hunk.b + 1},${b - hunk.b} @@`]
    hunk = null
  }
  diffs.forEach((diff, i) => {
    if (!keep[i]) end()
    else {
      if (!hunk) hunk = { a, b, at: result.push(null) - 1 }
      result.push(diff)
    }
    if (diff[0] !== INSERT) a++
    if (diff[0] !== DELETE) b++
  })
  end()
  return result.length ? result : [[null, '@@ -1,0 +1,0 @@']]
}

function printLines(diffs, truncated, options) {
  let header = ''
  if (!options.omitAnnotationLines) {
    const { aAnnotation, bAnnotation, aIndicator, bIndicator } = options
    let a = `${aIndicator} ${aAnnotation}`
    let b = `${bIndicator} ${bAnnotation}`
    if (options.includeChangeCounts) {
      const count = (operation) => String(diffs.filter((diff) => diff[0] === operation).length)
      const width = Math.max(aAnnotation.length, bAnnotation.length)
      const digits = Math.max(count(DELETE).length, count(INSERT).length)
      a = `${aIndicator} ${aAnnotation.padEnd(width)}  ${aIndicator} ${count(DELETE).padStart(digits)}`
      b = `${bIndicator} ${bAnnotation.padEnd(width)}  ${bIndicator} ${count(INSERT).padStart(digits)}`
    }
    header = `${a}\n${b}\n\n`
  }
  const lines = options.expand ? diffs : hunks(diffs, options.contextLines)
  const indicators = { [DELETE]: options.aIndicator, [INSERT]: options.bIndicator, [EQUAL]: options.commonIndicator }
  const body = lines.map(([operation, line], i) => {
    if (operation === null) return line
    const indicator = indicators[operation]
    if (line.length) return `${indicator} ${line}`
    if (indicator !== ' ') return indicator
    const placeholder = options.emptyFirstOrLastLinePlaceholder
    return (i === 0 || i === lines.length - 1) && placeholder ? `${indicator} ${placeholder}` : ''
  }).join('\n')
  return header + body + (truncated ? `\n${options.truncateAnnotation}` : '')
}

const emptyText = (lines) => lines.length === 1 && lines[0] === ''

function diffLines(a, b, options) {
  if (emptyText(a)) a = []
  if (emptyText(b)) b = []
  const limit = Math.max(Math.floor(options.truncateThreshold ?? 0), 0)
  const aLength = options.truncateThreshold ? Math.min(a.length, limit) : a.length
  const bLength = options.truncateThreshold ? Math.min(b.length, limit) : b.length
  const diffs = operations(a, b, aLength, bLength, false)
  return { diffs, truncated: aLength !== a.length || bLength !== b.length }
}

function unifiedLines(a, b, options) {
  const { diffs, truncated } = diffLines(a, b, options)
  return printLines(diffs, truncated, options)
}

// Lines are compared without indentation, and shown with it.
function unifiedDisplay(aShown, bShown, aCompare, bCompare, options) {
  if (emptyText(aShown) && emptyText(aCompare)) aShown = aCompare = []
  if (emptyText(bShown) && emptyText(bCompare)) bShown = bCompare = []
  if (aShown.length !== aCompare.length || bShown.length !== bCompare.length) return unifiedLines(aShown, bShown, options)
  const { diffs, truncated } = diffLines(aCompare, bCompare, options)
  let a = 0
  let b = 0
  for (const diff of diffs) {
    if (diff[0] === DELETE) diff[1] = aShown[a++]
    else {
      diff[1] = bShown[b++]
      if (diff[0] === EQUAL) a++
    }
  }
  return printLines(diffs, truncated, options)
}

// Two strings with several lines, compared by character and shown by line.
function unifiedStrings(a, b, options) {
  const multiline = a.includes('\n') || b.includes('\n')
  const left = multiline ? `${a}\n` : a
  const right = multiline ? `${b}\n` : b
  let aLength = left.length
  let bLength = right.length
  const limit = Math.max(Math.floor(options.truncateThreshold ?? 0), 0)
  if (options.truncateThreshold) {
    const cut = (text) => {
      if (!text.includes('\n')) return text.length
      const eol = text.includes('\r\n') ? '\r\n' : '\n'
      return `${text.split(eol, limit).join(eol)}\n`.length
    }
    aLength = cut(left)
    bLength = cut(right)
  }
  const diffs = operations(left, right, aLength, bLength, true)
  cleanup(diffs)
  // The newline added above does not count as something in common.
  const shared = diffs.some(([operation, text], i) => operation === EQUAL && (!multiline || i !== diffs.length - 1 || text !== '\n'))
  if (!shared) return unifiedLines(a.split('\n'), b.split('\n'), options)
  return printLines(alignLines(diffs), aLength !== left.length || bLength !== right.length, options)
}

const tagOf = (value) => Object.prototype.toString.call(value).slice(8, -1)

function kindOf(value) {
  if (value === null) return 'null'
  if (Array.isArray(value)) return 'array'
  if (typeof value !== 'object') return typeof value
  if (value.constructor === RegExp) return 'regexp'
  if (value.constructor === Map) return 'map'
  if (value.constructor === Set) return 'set'
  if (value.constructor === Date) return 'date'
  return 'object'
}

const PLUGINS = [...MARKUP, plugins.Error]
const FORMAT = { maxDepth: 20, plugins: PLUGINS }
const FALLBACK = { callToJSON: false, maxDepth: 8, plugins: PLUGINS }

function formatOptions(base, { compareKeys, printBasicPrototype, maxDepth }) {
  return { ...base, compareKeys, printBasicPrototype, maxDepth: maxDepth ?? base.maxDepth }
}

const NO_DIFF = 'Compared values have no visual difference.'

function objectDifference(a, b, config, options) {
  const flat = { ...config, indent: 0 }
  const aCompare = format(a, flat)
  const bCompare = format(b, flat)
  if (aCompare === bCompare) return NO_DIFF
  return unifiedDisplay(format(a, config).split('\n'), format(b, config).split('\n'), aCompare.split('\n'), bCompare.split('\n'), options)
}

function compareObjects(a, b, options) {
  let difference
  let threw = false
  try {
    difference = objectDifference(a, b, formatOptions(FORMAT, options), options)
  } catch {
    threw = true
  }
  if (difference !== undefined && difference !== NO_DIFF) return difference
  // Again without `toJSON`, which can hide the difference or throw.
  difference = objectDifference(a, b, formatOptions(FALLBACK, options), options)
  if (difference === NO_DIFF || threw) return difference
  return `Compared values serialize to the same structure.\nPrinting internal object structure without calling \`toJSON\` instead.\n\n${difference}`
}

// Vitest's `diff` of two values, which `this.utils.diff` gives to custom matchers.
export function diffValues(a, b, options) {
  if (Object.is(a, b)) return ''
  const config = settings(options)
  const kind = kindOf(a)
  let expected = kind
  let omit = false
  if (kind === 'object' && typeof a.asymmetricMatch === 'function') {
    // The type that a matcher of the user expects is not known.
    if (a.$$typeof !== Symbol.for('jest.asymmetricMatcher') || typeof a.getExpectedType !== 'function') return
    expected = a.getExpectedType()
    omit = expected === 'string'
  }
  if (expected !== kindOf(b)) {
    const shown = (value) => {
      const text = format(value, formatOptions(FALLBACK, config))
      return text.length <= 1e5 ? text : `${text.slice(0, 1e5)}...`
    }
    return `${config.aIndicator} ${config.aAnnotation}:\n${shown(a)}\n\n${config.bIndicator} ${config.bAnnotation}:\n${shown(b)}`
  }
  if (omit) return
  if (kind === 'string') return unifiedLines(a.split('\n'), b.split('\n'), config)
  if (kind === 'boolean' || kind === 'number') {
    const left = format(a, FORMAT)
    const right = format(b, FORMAT)
    return left === right ? '' : unifiedLines(left.split('\n'), right.split('\n'), config)
  }
  if (kind === 'map') return compareObjects(new Map(Array.from(a).sort()), new Map(Array.from(b).sort()), config)
  if (kind === 'set') return compareObjects(new Set(Array.from(a).sort()), new Set(Array.from(b).sort()), config)
  return compareObjects(a, b, config)
}

// A copy that can be written to, so that matchers can be swapped for values.
function clone(value, seen = new WeakMap()) {
  if (seen.has(value)) return seen.get(value)
  if (Array.isArray(value)) {
    const copy = Array.from({ length: value.length })
    seen.set(value, copy)
    for (let i = value.length - 1; i >= 0; i--) copy[i] = clone(value[i], seen)
    return copy
  }
  if (Object.prototype.toString.call(value) !== '[object Object]') return value
  const copy = Object.create(Object.getPrototypeOf(value))
  seen.set(value, copy)
  for (const key of ownKeys(value)) {
    const { enumerable } = Object.getOwnPropertyDescriptor(value, key)
    Object.defineProperty(copy, key, { enumerable, configurable: true, writable: true, value: clone(value[key], seen) })
  }
  return copy
}

function ownKeys(value) {
  if (value === Object.prototype || value === Function.prototype || value === RegExp.prototype) return []
  return [...Object.getOwnPropertyNames(value), ...Object.getOwnPropertySymbols(value)]
}

const isMatcher = (value) => tagOf(value) === 'Object' && typeof value.asymmetricMatch === 'function'
const isContainer = (a, b) => tagOf(a) === tagOf(b) && (tagOf(a) === 'Object' || tagOf(a) === 'Array')

// Puts values where matchers pass, so that the diff shows only what fails.
function replaceMatchers(actual, expected, seenActual = new WeakSet(), seenExpected = new WeakSet()) {
  const same = { actual, expected }
  if (actual instanceof Error && expected instanceof Error && actual.cause !== undefined && expected.cause === undefined) {
    delete actual.cause
    return same
  }
  if (isMatcher(expected)) {
    const sample = unwrap(expected, actual)
    return sample === undefined ? same : replaceMatchers(actual, sample, seenActual, seenExpected)
  }
  if (isMatcher(actual)) {
    const sample = unwrap(actual, expected)
    return sample === undefined ? same : replaceMatchers(sample, expected, seenActual, seenExpected)
  }
  if (actual === expected || !isContainer(actual, expected) || seenActual.has(actual) || seenExpected.has(expected)) return same
  seenActual.add(actual)
  seenExpected.add(expected)
  for (const key of ownKeys(expected)) {
    const want = expected[key]
    const got = actual[key]
    if (isMatcher(want)) {
      if (want.asymmetricMatch(got)) {
        expected[key] = got
        continue
      }
    } else if (isMatcher(got)) {
      if (got.asymmetricMatch(want)) {
        actual[key] = want
        continue
      }
    } else if (!isContainer(got, want)) continue
    const replaced = replaceMatchers(got, want, seenActual, seenExpected)
    if (replaced.actual !== got) actual[key] = replaced.actual
    if (replaced.expected !== want) expected[key] = replaced.expected
  }
  return same
}

// A failed `ObjectContaining` or `ArrayContaining`, as the plain value it checks.
function unwrap(matcher, other) {
  const name = matcher.toString()
  // A matcher that passes only fails with `.not`: keep it as it is.
  if ((name !== 'ObjectContaining' && name !== 'ArrayContaining') || matcher.asymmetricMatch(other)) return
  const { sample } = matcher
  if (name === 'ArrayContaining') return Array.isArray(sample) && Array.isArray(other) ? fillArray(matcher, sample, other) : undefined
  if (tagOf(sample) !== 'Object' || tagOf(other) !== 'Object') return
  // Keys that the matcher does not check come from the other side.
  const filled = Object.create(Object.getPrototypeOf(other), Object.getOwnPropertyDescriptors(other))
  return Object.defineProperties(filled, Object.getOwnPropertyDescriptors(sample))
}

// The other array in its order, with the items that it misses.
function fillArray(matcher, sample, other) {
  // The equality of the matcher, for one item.
  const includes = (array, item) => Object.create(matcher, { sample: { value: [item] } }).asymmetricMatch(array)
  const found = []
  const missing = []
  for (const item of sample) (includes(other, item) ? found : missing).push(item)
  const unmatched = [...other.keys()].filter((i) => !includes(found, other[i]))
  const filled = [...other]
  const comparable = (want, got) => isMatcher(want)
    ? ['ObjectContaining', 'ArrayContaining'].includes(want.toString()) && isContainer(got, want.sample)
    : isContainer(got, want)
  for (const item of missing) {
    // In place of an object that matched nothing, to show what differs inside.
    const at = unmatched.findIndex((i) => comparable(item, other[i]))
    if (at === -1) filled.push(item)
    else filled[unmatched.splice(at, 1)[0]] = item
  }
  return filled
}

const dots = (text) => text.replace(/\s+$/gm, (spaces) => '·'.repeat(spaces.length))

export function printDiffOrStringify(received, expected, options) {
  const short = (text) => typeof text === 'string' && text.length > 0 && text.length <= 2e4
  if (short(expected) && short(received) && expected !== received) {
    const config = settings(options)
    if (expected.includes('\n') || received.includes('\n')) return unifiedStrings(expected, received, config)
    const { aAnnotation, bAnnotation } = config
    const width = Math.max(aAnnotation.length, bAnnotation.length)
    const label = (name) => `${name}: ${' '.repeat(width - name.length)}`
    return `${label(aAnnotation)}${dots(stringify(expected))}\n${label(bAnnotation)}${dots(stringify(received))}`
  }
  const replaced = replaceMatchers(clone(received), clone(expected))
  return diffValues(replaced.expected, replaced.actual, options)
}

export const diff = (expected, received, options) => printDiffOrStringify(received, expected, options)

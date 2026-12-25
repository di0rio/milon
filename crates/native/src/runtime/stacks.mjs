// Shows places of the project's own files in stacks, and not of the compiled code.
import { dirname, isAbsolute, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'

const maps = new Map()
/** Remembers the source map of a compiled file. It is read only when an error needs it. */
export const addMap = (id, map) => (map ? maps.set(id, { map }) : maps.delete(id))

const DIGITS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'
const VALUES = new Map([...DIGITS].map((digit, value) => [digit, value]))

/** Reads the mappings into a list of `[column, source, line, column]` for each line. */
function read(id, map) {
  const { sources, sourceRoot = '', mappings } = typeof map === 'string' ? JSON.parse(map) : map
  const folder = dirname(id.split('?')[0])
  const files = sources.map(source => {
    if (source?.startsWith('file:')) return fileURLToPath(source).split(sep).join('/')
    const path = sourceRoot + (source ?? '')
    return (isAbsolute(path) ? path : resolve(folder, path)).split(sep).join('/')
  })
  // Each number continues from the last one of its kind, and only the first starts again.
  const last = [0, 0, 0, 0, 0]
  const lines = mappings.split(';').map(line => {
    last[0] = 0
    const places = []
    for (const segment of line.split(',')) {
      let [value, shift, field] = [0, 0, 0]
      for (const letter of segment) {
        const digit = VALUES.get(letter)
        value += (digit & 31) << shift
        shift += 5
        if (digit & 32) continue
        last[field++] += value & 1 ? -(value >>> 1) : value >>> 1
        value = shift = 0
      }
      if (field > 3) places.push([last[0], last[1], last[2], last[3]])
    }
    return places
  })
  return { files, lines }
}

/** The original place of a place in compiled code. Lines and columns start at 1. */
export function locate(id, line, column) {
  const entry = maps.get(id)
  if (!entry) return undefined
  entry.read ??= read(id, entry.map)
  const places = entry.read.lines[line - 1] ?? []
  let [low, high] = [0, places.length]
  while (low < high) {
    const middle = (low + high) >> 1
    if (places[middle][0] <= column - 1) low = middle + 1
    else high = middle
  }
  const place = places[low - 1]
  return place && { file: entry.read.files[place[1]], line: place[2] + 1, column: place[3] + 1 }
}

function toText(site) {
  const text = String(site)
  const file = site.getFileName?.()
  if (!file || !maps.has(file)) return text
  const [line, column] = [site.getLineNumber(), site.getColumnNumber()]
  const place = locate(file, line, column)
  const at = text.lastIndexOf(`${file}:${line}:${column}`)
  if (!place || at < 0) return text
  return `${text.slice(0, at)}${place.file}:${place.line}:${place.column}${text.slice(at + `${file}:${line}:${column}`.length)}`
}

function toHead(error) {
  try {
    return Error.prototype.toString.call(error)
  } catch {
    // Getters of the error can throw.
    return 'Error'
  }
}

/** Node calls this for each stack that somebody reads. */
export const prepareStackTrace = (error, sites) => [toHead(error), ...sites.map(site => `    at ${toText(site)}`)].join('\n')

/** The places in the code that led here, before anything turns them into text. */
export function callSites(limit = 10) {
  const { prepareStackTrace: before, stackTraceLimit } = Error
  Error.prepareStackTrace = (_, sites) => sites
  Error.stackTraceLimit = limit
  const sites = new Error('sites').stack
  Object.assign(Error, { prepareStackTrace: before, stackTraceLimit })
  return Array.isArray(sites) ? sites : []
}

/** The places that a stack names, in the project or not. */
export function framesOf(stack) {
  const frames = []
  for (const line of (stack ?? '').split('\n')) {
    const found = /^\s*at (?:async )?(?:.*\()?((?:file:\/\/)?(?:\/|[A-Za-z]:[\\/])[^()]*?):(\d+):(\d+)\)?$/.exec(line)
    if (!found) continue
    const path = found[1].startsWith('file:') ? fileURLToPath(found[1]) : found[1]
    frames.push({ file: path.split('?')[0].split(sep).join('/'), line: Number(found[2]), column: Number(found[3]) })
  }
  return frames
}

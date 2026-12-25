// Makes the coverage report, in a process of its own that starts together with the tests. It
// gives the same report as Vitest's provider, with the libraries that `@vitest/coverage-v8`
// depends on, and runs no code of Vitest.
import { execFile } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { dirname, join, relative, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { promisify } from 'node:util'
import { clean, list, slashes, open } from './config.mjs'

// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)
// milon reads two pipes in any order, so errors could come after the last message and get lost.
process.stderr.write = (text, encoding, callback = encoding) => {
  for (const line of String(text).split('\n')) if (line) send({ type: 'output', stream: 'stderr', text: line })
  if (typeof callback === 'function') callback()
  return true
}
const lines = createInterface({ input: process.stdin })[Symbol.asyncIterator]()
const next = async () => {
  const { value, done } = await lines.next()
  // milon is gone. Do not outlive it.
  if (done) process.exit(1)
  return JSON.parse(value)
}

const KEYS = ['lines', 'functions', 'statements', 'branches']
const UPDATE_MARKER = '\n// __VITEST_COVERAGE_MARKER__'

let opened
/** The settled `test.coverage`. */
let options
let reports
let libraries
/** `--changed` keeps only these files. */
let changed
/** What Rust compiled, by project and environment. */
const compiled = new Map()
/** The lock of the folder of the report, while this process holds it. */
let lock
let locked = false
let owns = false

function readOwner() {
  try {
    const owner = JSON.parse(readFileSync(lock, 'utf8'))
    return typeof owner?.pid === 'number' ? owner : null
  } catch {
    return null
  }
}

/**
 * From Vitest 5, one run at a time uses the folder of a report. The file has the same name and
 * content as Vitest's, so that each of the two sees the other.
 */
function acquire() {
  lock = join(tmpdir(), `vitest-coverage-${createHash('sha256').update(reports).digest('hex').slice(0, 16)}.lock`)
  const write = () => {
    try {
      writeFileSync(lock, JSON.stringify({ pid: process.pid, reportsDirectory: reports }), { flag: 'wx' })
      locked = true
    } catch (error) {
      if (error.code !== 'EEXIST') throw error
    }
    return locked
  }
  if (write()) return
  let owner = readOwner()
  let alive = false
  if (owner) {
    try {
      alive = process.kill(owner.pid, 0)
    } catch (error) {
      alive = error.code !== 'ESRCH'
    }
  }
  if (!alive) {
    rmSync(lock, { force: true })
    if (write()) return
    owner = readOwner()
  }
  throw new Error(`The coverage report directory "${reports}" is already in use by another Vitest process${owner ? ` (pid ${owner.pid})` : ''}. They would delete each other's reports.\nGive each run its own "coverage.reportsDirectory" or run them one after another.`)
}

function release() {
  if (!locked) return
  locked = false
  try {
    if (readOwner()?.pid === process.pid) rmSync(lock, { force: true })
  } catch {}
}
process.on('exit', release)
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, () => process.exit(1))

const remove = path => rmSync(path, { recursive: true, force: true, maxRetries: 10 })
const temporary = () => join(reports, '.tmp')

function cleanBefore() {
  if (opened.major >= 5) acquire()
  owns = true
  if (options.clean !== false) remove(reports)
  remove(temporary())
  // As in Vitest, the folder of the report exists while the report is made.
  mkdirSync(temporary(), { recursive: true })
}

function cleanAfter() {
  if (!owns) return
  owns = false
  try {
    remove(temporary())
    if (existsSync(reports) && readdirSync(reports).length === 0) remove(reports)
  } finally {
    release()
  }
}

async function loadLibraries() {
  const fromVitest = createRequire(`${opened.folder}/package.json`)
  const manifest = realpathSync(fromVitest.resolve('@vitest/coverage-v8/package.json'))
  const fromProvider = createRequire(manifest)
  const load = async (name, from = fromProvider) => {
    const module = await import(pathToFileURL(from.resolve(name)).href)
    return module.default && typeof module.default === 'object' ? module.default : module
  }
  const { version } = JSON.parse(readFileSync(manifest, 'utf8'))
  if (version !== opened.version) process.stderr.write(`Loaded vitest@${opened.version} and @vitest/coverage-v8@${version}. Mixed versions are not supported. Update your dependencies and make sure the versions match.\n`)

  // Vitest 5 has its own copies of istanbul, with the reporters inside.
  const own = Number.parseInt(version) >= 5
  const report = await load(own ? '@vitest/istanbul-lib-report' : 'istanbul-lib-report')
  const reporters = own ? null : await load('istanbul-reports')
  return {
    coverage: await load(own ? '@vitest/istanbul-lib-coverage' : 'istanbul-lib-coverage'),
    createContext: report.createContext,
    createReporter: own ? report.createAsync : (name, settings) => reporters.create(name, settings),
    convert: (await load('ast-v8-to-istanbul')).convert,
    mergeScripts: (await load('@bcoe/v8-coverage')).mergeScriptCovs,
    colors: await load('tinyrainbow'),
    magicast: () => load('magicast'),
    // Vitest depends on them, and matches the lists of files with them.
    picomatch: (await import(pathToFileURL(fromVitest.resolve('picomatch')).href)).default,
    glob: (await load('tinyglobby', fromVitest)).glob,
  }
}

const roots = () => (list(opened.root.config.project).length > 0 ? [...new Set(opened.projects.map(it => it.config.root))] : [opened.root.config.root]).map(slashes)

const known = new Map()
let matchers
function isIncluded(path, root) {
  const file = slashes(path.split(/[?#]/)[0])
  if (known.has(file)) return known.get(file)
  const all = root ? [root] : roots()
  const inside = all.find(root => file === root || file.startsWith(`${root}/`))
  const { picomatch } = libraries
  // Vitest 5 compares paths from the root, and older ones any part of the whole path.
  const old = opened.major < 5
  matchers ??= old ? { exclude: () => false, include: picomatch(options.include || '**', { contains: true, dot: true, ignore: options.exclude }) } : {
    exclude: options.exclude.length > 0 ? picomatch(options.exclude, { dot: true }) : () => false,
    include: options.include ? picomatch(options.include, { dot: true, ignore: options.exclude }) : () => true,
  }
  // Files outside the roots can be matched by absolute or "../" patterns.
  const names = old ? [file] : inside ? [slashes(relative(inside, file))] : [file, ...all.map(root => slashes(relative(root, file)))]
  let included = (!!inside || options.allowExternal !== false) && !names.some(matchers.exclude) && names.some(matchers.include)
  if (included && changed) included = changed.includes(file)
  known.set(file, included)
  return included
}

/** The files of `--changed`, as Vitest asks Git for them. */
async function changedFiles(since) {
  const { config } = opened.root
  const provider = config.experimental?.vcsProvider
  if (provider && provider !== 'git') throw new Error(`milon cannot measure the coverage of changed files with "experimental.vcsProvider". Run \`vitest run --coverage\` for this.`)
  const git = async (args, cwd) => (await promisify(execFile)('git', args, { cwd, maxBuffer: 1 << 28 })).stdout
  try {
    const root = resolve(config.root, (await git(['rev-parse', '--show-cdup'], config.root)).trim())
    const commands = [
      ['diff', '--cached', '--name-only', '-z'],
      ['ls-files', '-z', '--other', '--modified', '--exclude-standard'],
    ]
    if (typeof since === 'string') commands.unshift(['diff', '--name-only', '-z', `${since}...HEAD`])
    const found = await Promise.all(commands.map(args => git(args, root)))
    return found.flatMap(text => text.split('\0').filter(Boolean)).map(file => slashes(resolve(root, file)))
  } catch {
    // Vitest measures every file when Git cannot say.
    return undefined
  }
}

async function inGroups(items, work) {
  const size = Math.max(1, options.processingConcurrency || 1)
  for (let at = 0; at < items.length; at += size) await Promise.all(items.slice(at, at + size).map(work))
}

/**
 * V8 counts by position in the code that ran, and that came from Rust. Vite would compile the
 * file again, in its own way, so it only compiles what Rust did not.
 */
async function transform(project, environment, url) {
  if (project.config.experimental?.viteModuleRunner === false) throw new Error('milon cannot measure coverage with "experimental.viteModuleRunner: false". Run `vitest run --coverage` for this.')
  const module = compiled.get(`${project.name}\0${environment}`)?.[url]
  // A new map each time, because it is changed below.
  if (module) return { code: module[0], map: JSON.parse(module[1]) }
  return project.server.environments[environment].transformRequest(url)
}

async function sourceOf(url, compile, functions) {
  const path = /^file:\/\/\/\w:\//.test(url) ? url.slice(8) : url.replace(/^file:\/\//, '')
  const result = await compile(path).catch(() => null)
  const { code, map } = result ?? {}
  if (code === undefined || code === null) {
    // A test can make a file and remove it again. Its text only needs the right length.
    const length = () => functions.reduce((end, it) => it.ranges.reduce((end, range) => Math.max(end, range.endOffset), end), 0)
    return { code: await readFile(fileURLToPath(url), 'utf8').catch(() => '/'.repeat(length())) }
  }
  if (map) {
    map.sources = (map.sources || []).filter(it => it !== null && it !== undefined).map(it => new URL(it, url).href)
    if (map.sources.length === 0) map.sources.push(url)
  }
  return { code, map }
}

const isName = (node, name) => node?.type === 'Identifier' && node.name === name
const startsName = (node, start) => node?.type === 'Identifier' && node.name.startsWith(start)
const isImportMeta = node => node?.type === 'MetaProperty' && node.meta.name === 'import' && node.property.name === 'meta'

/** What Vite and its plugins add to a file is not code of the user. */
function ignoreNode(node, type) {
  const all = 'ignore-this-and-nested-nodes'
  if (type === 'statement' && node.type === 'VariableDeclarator') {
    const { id, init } = node
    if (startsName(id, '__vite_ssr_import_') || isName(id, '__vite_ssr_export_default__')) return true
    if (init?.type === 'MemberExpression' && init.object.type === 'MemberExpression' && startsName(init.object.object, '__vite_ssr_import_')) return true
    // The helper around the namespace of a CommonJS import.
    if (init?.type === 'CallExpression' && init.callee.type === 'ArrowFunctionExpression' && startsName(init.arguments[0], '__vite__cjsImport')) return all
  }
  if (type === 'statement' && node.type === 'ExpressionStatement') {
    const { expression } = node
    const left = expression.type === 'AssignmentExpression' && expression.left.type === 'MemberExpression' ? expression.left : null
    if (left && (isName(left.object, '__vite_ssr_exports__') || isName(left.object, '__vite_ssr_import_meta__') || (isImportMeta(left.object) && isName(left.property, 'env')))) return true
    // Decorators of SWC.
    if (expression.type === 'CallExpression' && isName(expression.callee, '_ts_decorate')) return all
  }
  if (type === 'branch' && node.type === 'ConditionalExpression') {
    const test = node.test.type === 'UnaryExpression' && node.test.operator === '!' ? node.test.argument : node.test
    if (test.type === 'MemberExpression' && startsName(test.object, '__vite__cjsImport') && isName(test.property, '__esModule')) return true
  }
  // Tests inside the source, behind `if (import.meta.vitest)`.
  if ((type === 'branch' || type === 'statement') && node.type === 'IfStatement') {
    const { test } = node
    if (test.type === 'MemberExpression' && isName(test.property, 'vitest') && (isName(test.object, '__vite_ssr_import_meta__') || isImportMeta(test.object))) return all
  }
  return options.ignoreNode?.(node, type)
}

const emptyMap = () => libraries.coverage.createCoverageMap({})

async function toIstanbul(url, wrapperLength, { code, map }, functions) {
  let ast
  try {
    ast = await opened.module.parseAstAsync(code)
  } catch (error) {
    console.error(`Failed to parse ${url}. Excluding it from coverage.\n`, error)
    return {}
  }
  return libraries.convert({ code, sourceMap: map, ast, coverage: { functions, url }, ignoreClassMethods: options.ignoreClassMethods, wrapperLength, ignoreNode })
}

async function measuredCoverage(measured) {
  // The last result of the same tests counts.
  const files = new Map()
  for (const { coverage, environment, projectName, testFiles } of measured) {
    const name = projectName || ''
    if (!files.has(name)) files.set(name, new Map())
    const environments = files.get(name)
    if (!environments.has(environment)) environments.set(environment, new Map())
    environments.get(environment).set(testFiles.join(), coverage)
  }
  const map = emptyMap()
  for (const [name, environments] of files) {
    const project = opened.projects.find(it => it.name === name) ?? opened.root
    for (const [environment, results] of environments) {
      const scripts = new Map()
      await inGroups([...results.values()], async file => {
        for (const script of JSON.parse(await readFile(file, 'utf8')).result) {
          const previous = scripts.get(script.url)
          const merged = libraries.mergeScripts(previous ? [previous, script] : [script])
          merged.startOffset ||= previous?.startOffset || script.startOffset || 0
          scripts.set(script.url, merged)
        }
      })
      const wanted = [...scripts.values()].filter(({ url }) => {
        try {
          return isIncluded(fileURLToPath(url))
        } catch {
          // Not a file, such as a virtual module.
          return false
        }
      })
      await inGroups(wanted, async ({ url: encoded, functions, startOffset }) => {
        const url = decodeURIComponent(encoded)
        const source = await sourceOf(url, path => transform(project, environment, path), functions)
        map.merge(await toIstanbul(url, startOffset, source, functions))
      })
    }
  }
  return map
}

/** The files of `coverage.include` that no test loaded. */
async function untestedCoverage(tested) {
  const map = emptyMap()
  if (!options.include) return map
  const seen = new Set(tested.map(slashes))
  const found = await Promise.all(
    roots().map(async root => {
      const files = (await libraries.glob(options.include, { cwd: root, ignore: options.exclude, absolute: true, dot: true, onlyFiles: true }))
        .map(slashes)
        .filter(file => !seen.has(file) && isIncluded(file, root))
      return changed ? changed.filter(file => files.includes(file)) : files
    }),
  )
  const projects = new Set([...opened.projects, opened.root])
  const compile = async path => {
    let problem
    for (const project of projects) {
      if (project !== opened.root && !slashes(path).startsWith(`${slashes(project.config.root)}/`)) continue
      try {
        const { environment } = project.config
        return await transform(project, environment === 'jsdom' || environment === 'happy-dom' ? 'client' : 'ssr', path)
      } catch (error) {
        problem = error
      }
    }
    throw problem
  }
  await inGroups(found.flat(), async file => {
    // Not `pathToFileURL`, which encodes parts of the name.
    const url = `file://${file.startsWith('/') ? '' : '/'}${file}`
    map.merge(await toIstanbul(url, 0, await sourceOf(url, compile, []), []))
  })
  return map
}

/** The thresholds of one glob. */
function ofGlob(entry) {
  if (!entry || typeof entry !== 'object') return {}
  return Object.fromEntries(KEYS.map(key => [key, entry[100] === true ? 100 : typeof entry[key] === 'number' ? entry[key] : undefined]))
}

/** Each set of thresholds with the files it is about. The first one is for all files. */
function thresholdSets(map) {
  const { thresholds } = options
  const set = (glob, files, values, perFile) => {
    const coverage = emptyMap()
    for (const file of files) coverage.addFileCoverage(map.fileCoverageFor(file))
    // Before Vitest 5, only the `perFile` at the top counts, and it counts for every glob.
    if (opened.major < 5) perFile = !!thresholds.perFile
    return { glob, coverage, values, perFile: perFile === true, each: perFile && typeof perFile === 'object' ? ofGlob(perFile) : null }
  }
  const all = Object.fromEntries(KEYS.map(key => [key, thresholds[100] ? 100 : thresholds[key]]))
  const sets = [set(null, map.files(), all, thresholds.perFile)]
  for (const [glob, entry] of Object.entries(thresholds)) {
    if (['perFile', 'autoUpdate', '100', ...KEYS].includes(glob)) continue
    const matches = libraries.picomatch(glob)
    const files = map.files().filter(file => matches(slashes(relative(opened.root.config.root, file))))
    sets.push(set(glob, files, ofGlob(entry), entry?.perFile))
  }
  return sets
}

/** A positive threshold is a percentage to reach. A negative one is how many can be uncovered. */
function check(values, summary, file, label) {
  for (const key of KEYS) {
    const threshold = values[key]
    if (threshold === undefined) continue
    const { pct, total, covered } = summary.data[key]
    let message
    if (threshold >= 0) {
      if (pct < threshold) message = `ERROR: Coverage for ${key} (${pct}%) does not meet ${label} threshold (${threshold}%)`
    } else if (total - covered > -threshold) message = `ERROR: Uncovered ${key} (${total - covered}) exceed ${label} threshold (${-threshold})`
    if (!message) continue
    process.exitCode = 1
    console.error(file ? `${message} for ${slashes(relative('./', file))}` : message)
  }
}

function checkThresholds(sets) {
  for (const { glob, coverage, values, perFile, each } of sets) {
    const label = glob === null ? 'global' : `"${glob}"`
    const files = () => coverage.files().sort()
    const of = file => coverage.fileCoverageFor(file).toSummary()
    if (!perFile) check(values, coverage.getCoverageSummary(), null, label)
    else for (const file of files()) check(values, of(file), file, label)
    if (each) for (const file of files()) check(each, of(file), file, 'per-file')
  }
}

/** Finds the object of the config inside what the file exports. */
function writtenConfig(module) {
  const defined = node => {
    if (node.$type !== 'function-call' || node.$callee !== 'defineConfig') return
    const [first] = node.$args
    if (first.$type === 'object') return first
    if (first.$type === 'arrow-function-expression') return first.$body.$type === 'object' ? first.$body : merged(first.$body)
  }
  const merged = node => {
    if (node.$type !== 'function-call' || node.$callee !== 'mergeConfig') return
    for (const argument of node.$args) {
      const found = defined(argument)
      if (found) return found
    }
  }
  const exported = module.exports.default
  const config = exported.$type === 'object' ? exported : (defined(exported) ?? merged(exported))
  if (!config) throw new Error('Failed to update coverage thresholds. Configuration file is too complex.')
  if (typeof config.test?.coverage?.thresholds !== 'object') throw new Error('Unable to parse thresholds from configuration file: Expected config.test.coverage.thresholds to be an object')
  return config
}

/** `thresholds.autoUpdate` writes better numbers into the config file. */
async function updateThresholds(sets) {
  const file = opened.root.vite.configFile
  if (!file) throw new Error('Missing configurationFile. The "coverage.thresholds.autoUpdate" can only be enabled when configuration file is used.')
  const { parseModule } = await libraries.magicast()
  const module = parseModule(`${await readFile(file, 'utf8')}${UPDATE_MARKER}`)
  const written = writtenConfig(module).test.coverage.thresholds
  const { autoUpdate } = options.thresholds
  const format = typeof autoUpdate === 'function' ? autoUpdate : value => value
  let updated = false
  for (const { glob, coverage, values, perFile } of sets) {
    const summaries = perFile ? coverage.files().map(file => coverage.fileCoverageFor(file).toSummary()) : [coverage.getCoverageSummary()]
    if (summaries.length === 0) continue
    for (const key of KEYS) {
      const threshold = values[key]
      if (threshold === undefined) continue
      let better
      if (threshold >= 0) {
        const actual = Math.min(...summaries.map(it => it[key].pct))
        if (actual > threshold) better = actual
      } else {
        const actual = Math.max(...summaries.map(it => it[key].total - it[key].covered))
        // A threshold of 0 would mean 0%, so all covered is written as 100%.
        if (actual < -threshold) better = actual === 0 ? 100 : -actual
      }
      if (better === undefined) continue
      updated = true
      const target = glob === null ? written : written[glob]
      target[key] = format(better, threshold)
    }
  }
  if (!updated) return
  console.log('Updating thresholds to configuration file. You may want to push with updated coverage thresholds.')
  writeFileSync(file, module.generate().code.replace(UPDATE_MARKER, ''))
}

async function writeReports(map, allTestsRun) {
  const { colors, createContext, createReporter } = libraries
  const context = createContext({ dir: reports, coverageMap: map, watermarks: options.watermarks })
  if (options.reporter.some(([name]) => ['text', 'text-summary', 'text-lcov', 'teamcity'].includes(name))) {
    console.log(colors.blue(' % ') + colors.dim('Coverage report from ') + colors.yellow('v8'))
  }
  for (const [name, settings] of options.reporter) {
    const reporter = await createReporter(name, { skipFull: options.skipFull, projectRoot: opened.root.config.root, ...settings })
    reporter.execute(context)
  }
  if (!options.thresholds) return
  const sets = thresholdSets(map)
  checkThresholds(sets)
  if (options.thresholds.autoUpdate && allTestsRun) await updateThresholds(sets)
}

/** Each part can run on another machine, with the project in another folder. */
function readSaved(file) {
  const { root, untested, coverage } = JSON.parse(readFileSync(file, 'utf8'))
  const here = path => (path.startsWith(root) ? process.cwd() + path.slice(root.length) : path)
  return { untested, coverage: Object.fromEntries(Object.values(coverage).map(it => [here(it.path), { ...it, path: here(it.path) }])) }
}

try {
  const { options: given, merge } = await next()
  // Before the folder of the report is cleaned, because they can be in it.
  const saved = merge?.map(readSaved)
  opened = await open({ root: process.cwd(), options: { ...given, coverage: { ...given.coverage, enabled: true } }, serve: true })
  const { config } = opened.root
  options = config.coverage
  reports = slashes(resolve(config.root, options.reportsDirectory || './coverage'))
  libraries = await loadLibraries()
  // Only once it owns the folder of the report. Another run can hold it.
  cleanBefore()
  if (options.changed || config.changed) changed = await changedFiles(options.changed || config.changed)

  if (saved) {
    const map = emptyMap()
    for (const { coverage } of saved) map.merge(coverage)
    if (saved.some(it => it.untested)) map.merge(await untestedCoverage(map.files()))
    await writeReports(map, true)
  } else {
    const { measured, sources, all_files: allTestsRun, failed, file } = await next()
    if (!failed || options.reportOnFailure) {
      for (const { project, environment, modules } of JSON.parse(readFileSync(sources, 'utf8'))) compiled.set(`${project}\0${environment}`, modules)
      const map = await measuredCoverage(measured)
      // A part for `milon merge` leaves out the files without tests. They would hide that
      // another part ran them: each compiler gives its own positions, and a line counts twice.
      const untested = !!options.include && (allTestsRun || options.cleanOnRerun === false)
      if (untested && !file) map.merge(await untestedCoverage(map.files()))
      map.filter(path => existsSync(path) && (!options.excludeAfterRemap || isIncluded(path)))
      if (file) {
        // The folder of the report was emptied, and it can hold this one.
        mkdirSync(dirname(file), { recursive: true })
        writeFileSync(file, JSON.stringify({ root: process.cwd(), untested, coverage: map }))
      } else await writeReports(map, allTestsRun)
    }
  }
  cleanAfter()
  // A missed threshold only sets the exit code.
  send({ type: 'covered', passed: !process.exitCode })
} catch (error) {
  try {
    cleanAfter()
  } catch {}
  send({ type: 'broken', message: clean(error?.message ?? error) })
}

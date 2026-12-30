// Runs inside Node, started by engine.rs with the project root as the working directory.
// Translates the Vitest Node API into the milon protocol (crates/protocol).
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, relative, resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { Writable } from 'node:stream'
import { fileURLToPath } from 'node:url'
import { inspect, stripVTControlCharacters } from 'node:util'

const PROTOCOL_VERSION = 1
const OLDEST_VITEST = 3

// Vitest workers inherit these flags, and `--input-type` and `--eval` break them.
process.execArgv = []

// The Vitest CLI sets these, but its Node API does not. Without them Vite picks
// NODE_ENV=development, and code under test takes other branches than in `vitest run`.
process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

const { watch, coverage, bail, shard, shard_times: shardTimes, since_last_run: sinceLastRun, options, coverage_file: coverageFile, only_types: onlyTypes, without_types: withoutTypes } = JSON.parse(process.argv[1])
const COVERAGE_WHILE_WATCHING = 'Coverage is measured only by `milon run`.'

const writeStdout = process.stdout.write.bind(process.stdout)
// The leading newline ends any partial line that other code left on stdout.
const emit = event => writeStdout(`\n\x1e${JSON.stringify(event)}\n`)

const root = process.cwd()
const toPath = file => relative(root, file).replaceAll('\\', '/')
// Test names and messages are printed on a terminal, so they must not control it.
const clean = value => stripVTControlCharacters(String(value ?? ''))
// A test can throw any object, and `String` fails for the copies that Vitest makes of them.
const describe = value => (typeof value === 'object' && value ? inspect(value, { breakLength: Infinity }).replaceAll('[Object: null prototype] ', '') : value)

const fileId = (project, moduleId) => ({
  path: toPath(moduleId),
  ...(project.name && { project: project.name }),
})

function toError(error) {
  // Vitest adds `stacks` to what the test threw.
  const { stacks = [], ...thrown } = error ?? {}
  let message = clean(describe(error?.message ?? (typeof error === 'object' ? thrown : error)))
  const seen = new Set([error])
  for (let cause = error?.cause; cause && !seen.has(cause); cause = cause.cause) {
    seen.add(cause)
    message += `\nCaused by: ${clean(describe(cause.message ?? cause))}`
  }
  return {
    name: clean(error?.name ?? 'Error'),
    message,
    diff: error?.diff ? clean(error.diff) : null,
    stack: stacks.map(({ file, line, column }) => ({ path: toPath(file), line, column })),
  }
}

function testPath(test) {
  const names = [clean(test.name)]
  for (let node = test.parent; node.type === 'suite'; node = node.parent) names.unshift(clean(node.name))
  return names
}

// A file that was cancelled before it ran is still `queued` or `pending`.
const toStatus = state => (state === 'passed' || state === 'failed' ? state : 'skipped')

let startedAt = 0
let running = false
let complete = false
/** The user asked for the end of the run. Vitest itself also ends it early, for `bail`. */
let cancelling = false
let finish
const unfinished = new Set()
/** The files that failed. Vitest can say `passed` when the compiler of the type tests runs again. */
const broken = new Set()
const reported = new Set()
/** Shown when their file ended, before Vitest reported them. */
const early = new Set()

/** Logs that show up only when their test fails. */
const quiet = new Map()

const printQuiet = id => {
  for (const log of quiet.get(id) ?? []) printLog(log, vitest.config.onConsoleLog)
  quiet.delete(id)
}

/** The first place of a stack that is not in a package. */
function placeOf(stack) {
  for (const line of String(stack).split('\n')) {
    const found = /^\s*at (?:async )?(?:.*\()?((?:file:\/\/)?(?:\/|[A-Za-z]:[\\/])[^()]*?):(\d+):(\d+)\)?$/.exec(line)
    if (!found || /[\\/]node_modules[\\/]/.test(found[1])) continue
    return `${toPath(found[1].startsWith('file:') ? fileURLToPath(found[1]) : found[1])}:${found[2]}:${found[3]}`
  }
}

function* leaks() {
  const seen = new Set()
  for (const { type, filename, stack } of vitest.state.leakSet ?? []) {
    const at = placeOf(stack)
    if (!at) continue
    const text = `${type} leaking in ${toPath(filename)} at ${at}`
    if (!seen.has(text)) yield text
    seen.add(text)
  }
}

const toAnnotation = ({ type, message, location }) => ({
  kind: clean(type),
  message: clean(message),
  at: location ? { path: toPath(location.file), line: location.line, column: location.column } : null,
})

function printLog(log, onConsoleLog) {
  const task = log.taskId && vitest.state.idMap.get(log.taskId)
  const entity = task && vitest.state.getReportedEntity(task)
  if (onConsoleLog?.(log.content, log.type, entity) === false) return
  const owner = entity?.type === 'module' ? entity : entity?.module
  emit({
    type: 'log',
    stream: log.type,
    text: clean(log.content).trimEnd(),
    file: owner ? fileId(owner.project, owner.moduleId) : null,
  })
}

/** The type tests so far, while watching. */
const typeTests = new Map()
/** The ones of this run without a result. */
const waiting = new Set()
const typeKey = (project, id) => `${project.name}:${id}`
/** The compiler goes on to report type tests that were deleted. */
const isGone = ({ project, moduleId }) => typeTests.has(typeKey(project, moduleId)) && !existsSync(moduleId)

/** The compiler checks all type tests of a project at once, also when one of them changed. */
function withTypes(specifications) {
  const types = specifications.filter(({ pool }) => pool === 'typescript')
  if (!watch || types.length === 0) return specifications
  for (const spec of types) typeTests.set(typeKey(spec.project, spec.moduleId), spec)
  const checked = new Set(types.map(({ project }) => project))
  return [...specifications.filter(({ pool }) => pool !== 'typescript'), ...[...typeTests.values()].filter(spec => checked.has(spec.project) && !isGone(spec))]
}

const inOrder = new WeakSet()

/**
 * The compiler can say that it starts and that it is done at once. Vitest then handles both at the
 * same time, and loses results or the end of the run.
 */
function keepOrder(checker) {
  if (!watch || !checker?._onWatcherRerun || inOrder.has(checker)) return
  inOrder.add(checker)
  const { _onWatcherRerun: start, prepareResults } = checker
  let started
  checker._onWatcherRerun = () => (started = start())
  checker.prepareResults = async output => {
    await started
    return prepareResults.call(checker, output)
  }
}

/** Nothing changed, so the compiler has nothing to say, and Vitest reports no file. */
function repeatTypes() {
  for (const key of [...waiting]) {
    const { project, moduleId } = typeTests.get(key)
    const file = project.typechecker?.getTestFiles().find(({ filepath }) => filepath === moduleId)
    const module = file && vitest.state.getReportedEntity(file)
    if (!module) continue
    for (const test of module.children.allTests()) reporter.onTestCaseResult(test)
    reporter.onTestModuleEnd(module)
  }
}

const reporter = {
  onTestRunStart(started) {
    const specifications = withTypes(started)
    startedAt = performance.now()
    unfinished.clear()
    broken.clear()
    reported.clear()
    early.clear()
    quiet.clear()
    waiting.clear()
    if (watch) for (const { pool, project, moduleId } of specifications) if (pool === 'typescript') waiting.add(typeKey(project, moduleId))
    running = true
    cancelling = false
    // A failure of the last run stays here, and nobody starts Vitest again while watching.
    if (watch) process.exitCode = undefined
    emit({
      type: 'run_started',
      files: specifications.map(spec => fileId(spec.project, spec.moduleId)),
      complete,
    })
    if (vitest.config.sequence.sequencer.name === 'RandomSequencer' || vitest.projects.some(({ config }) => config.sequence.shuffle)) {
      emit({ type: 'log', stream: 'stdout', text: `Random order, with the seed ${vitest.getSeed?.() ?? vitest.config.sequence.seed}`, file: null })
    }
    // Runs that Vitest starts by itself cover only what changed.
    complete = false
  },
  onTestModuleQueued(module) {
    keepOrder(module.project.typechecker)
    // The compiler watches the files too, and Vitest does not announce the runs that it starts.
    if (!running) reporter.onTestRunStart([...typeTests.values()].filter(({ project }) => project.name === module.project.name))
    if (isGone(module)) return
    unfinished.add(module.id)
    emit({ type: 'file_started', file: fileId(module.project, module.moduleId) })
  },
  onTestCaseResult(test) {
    if (isGone(test.module) || early.delete(test.id)) return
    reported.add(test.id)
    if (test.result().state === 'failed') printQuiet(test.id)
    const { state, errors } = test.result()
    const diagnostic = test.diagnostic()
    emit({
      type: 'test_finished',
      file: fileId(test.project, test.module.moduleId),
      test: {
        id: test.id,
        path: testPath(test),
        status: toStatus(state),
        duration_ms: diagnostic?.duration ?? 0,
        flaky: diagnostic?.flaky ?? false,
        errors: (errors ?? []).map(toError),
        kind: test.options.mode === 'todo' ? 'todo' : test.options.fails && state === 'passed' ? 'expected_failure' : 'usual',
        note: test.result().note ? clean(test.result().note) : null,
        annotations: (test.annotations?.() ?? []).map(toAnnotation),
      },
    })
  },
  onTestModuleEnd(module) {
    waiting.delete(typeKey(module.project, module.moduleId))
    if (isGone(module)) return
    unfinished.delete(module.id)
    const cutShort = module.state() === 'queued' || module.state() === 'pending'
    // Vitest marks the tests it did not reach as skipped, like the ones skipped on purpose.
    const missesTests = module.state() !== 'failed' && [...module.children.allTests('skipped')].length > 0
    if (vitest.isCancelling && (cutShort || missesTests)) {
      emit({ type: 'file_interrupted', file: fileId(module.project, module.moduleId) })
      return
    }
    // A test can fail without running, such as `.only` in CI. And on a busy machine Vitest
    // reports the end of a file before some of its tests, which come later.
    for (const test of module.children.allTests()) {
      if (reported.has(test.id) || test.result().state === 'pending') continue
      reporter.onTestCaseResult(test)
      early.add(test.id)
    }
    if (module.state() === 'failed') {
      broken.add(module.id)
      printQuiet(module.id)
    } else broken.delete(module.id)
    const timing = module.diagnostic()
    emit({
      type: 'file_finished',
      file: fileId(module.project, module.moduleId),
      status: toStatus(module.state()),
      // A hook can also fail inside a `describe`, and then no test and no file has the error.
      errors: [module, ...module.children.allSuites()].flatMap(suite => suite.errors()).map(toError),
      timings: {
        environment: timing.environmentSetupDuration,
        setup: timing.setupDuration,
        import: timing.collectDuration,
        tests: timing.duration,
      },
      obsolete: (vitest.snapshot.summary.uncheckedKeysByFile ?? []).filter(({ filePath }) => filePath === module.moduleId).flatMap(({ keys }) => keys.map(clean)),
    })
  },
  onUserConsoleLog(log) {
    const { silent, onConsoleLog } = vitest.config
    if (silent === true) return
    if (silent === 'passed-only') {
      // Vitest gives no result yet, so they wait for it.
      quiet.set(log.taskId, [...(quiet.get(log.taskId) ?? []), log])
      return
    }
    printLog(log, onConsoleLog)
  },
  onTestRemoved(file) {
    if (file) emit({ type: 'file_removed', path: toPath(file) })
  },
  onTestRunEnd(modules, errors, reason) {
    // The compiler started again before the last run was over, and this is its real end.
    if (watch && !running) process.exitCode = undefined
    running = false
    for (const text of leaks()) emit({ type: 'warning', message: text })
    // Vitest 3 skips onTestModuleEnd when a file fails to import, and every version does it
    // for a file that never started.
    for (const module of modules) {
      if (unfinished.has(module.id)) reporter.onTestModuleEnd(module)
      else if (vitest.isCancelling && module.state() === 'queued') emit({ type: 'file_interrupted', file: fileId(module.project, module.moduleId) })
    }
    if (!cancelling) repeatTypes()
    // Enough failures end a run like the user does.
    if (reason === 'interrupted' && !cancelling) reason = 'failed'
    // Vitest reports `passed` here and turns unhandled errors into a failure later, in its CLI.
    const failed = errors.length > 0 && !vitest.config.dangerouslyIgnoreUnhandledErrors
    finish = () => emit({
      type: 'run_finished',
      // A missed coverage threshold only sets the exit code.
      outcome: (failed || broken.size > 0 || process.exitCode) && reason === 'passed' ? 'failed' : reason,
      duration_ms: performance.now() - startedAt,
      errors: errors.map(error => ({
        path: error?.VITEST_TEST_PATH ? toPath(error.VITEST_TEST_PATH) : null,
        error: toError(error),
      })),
    })
    // `run` says it after the coverage report, which comes later and can fail the run.
    if (!vitest.config.coverage.enabled) finish()
  },
}

function fatal(message) {
  emit({ type: 'fatal', message: clean(message) })
  exit(1)
}

// Exit from the callback: on Windows, pipes are asynchronous and would lose the last events.
const exit = code => writeStdout('', () => process.exit(code))

function logStream(stream) {
  const output = new Writable({
    write(chunk, _encoding, done) {
      const text = clean(chunk).trim()
      if (text) emit({ type: 'log', stream, text, file: null })
      done()
    },
  })
  // Vitest 4 pipes each worker into this stream, and a pipe ends its target when the
  // worker exits. That would drop everything logged afterwards.
  output.end = () => output
  return output
}

async function loadVitest() {
  try {
    return await import('vitest/node')
  } catch (error) {
    if (error.code !== 'ERR_MODULE_NOT_FOUND') throw error
    throw new Error(
      `Vitest is not installed in ${root}. Run milon inside a package that uses Vitest, or install it with: npm install -D vitest`,
    )
  }
}

let vitest

/** milon runs the other tests. While watching, Vitest must not take them for its own. */
function prepareTypes() {
  if (!onlyTypes || !watch) return
  for (const { config } of vitest.projects) {
    config.typecheck.only = true
    config.include = []
    config.includeSource = []
  }
}

async function prepareCoverage() {
  if (!vitest.config.coverage.enabled) return
  if (watch) {
    // Measuring on every save is slow, and `milon run` gives the full answer.
    for (const { config } of [vitest, ...vitest.projects]) config.coverage.enabled = false
    emit({ type: 'warning', message: COVERAGE_WHILE_WATCHING })
    return
  }
  // Vitest does this only in its own `start`, which milon does not call.
  await vitest.initCoverageProvider()
  await vitest.coverageProvider?.clean(vitest.config.coverage.clean)
  if (coverageFile && vitest.coverageProvider) keepForMerge(vitest.coverageProvider, coverageFile)
}

const cancel = () => {
  cancelling = true
  return vitest.cancelCurrentRun('keyboard-input')
}

/** The tests that load a file of `changed`. */
async function affected(changed, found, filters) {
  const everyTest = [vitest.vite, ...vitest.projects.map(({ vite }) => vite)]
    .flatMap(({ config }) => [config.configFile, ...config.configFileDependencies])
    .concat([vitest, ...vitest.projects].flatMap(({ config }) => [config.globalSetup ?? [], config.setupFiles ?? []].flat()))
    .filter(Boolean)
    .map(file => resolve(file))
  const file = changed.find(file => everyTest.includes(resolve(file)))
  if (file) {
    emit({ type: 'warning', message: `${toPath(file)} changed, so every test runs.` })
    return found
  }
  // Vitest cannot tell which tests imported it.
  const gone = changed.find(file => !existsSync(file))
  if (gone) {
    emit({ type: 'warning', message: `${toPath(gone)} is gone, so every test runs.` })
    return found
  }
  vitest.config.related = changed
  return vitest.getRelevantTestSpecifications(filters)
}

/** How many milliseconds each file takes, by its name in the reports. */
const times = new Map(shardTimes ? Object.entries(JSON.parse(readFileSync(shardTimes, 'utf8'))) : [])

/** See `take_shard` in the native engine. Both must split in the same way. */
function takeShard(specifications) {
  const key = spec => [createHash('sha1').update(`/${toPath(spec.moduleId)}`).digest('hex'), spec.project.name || '']
  const sorted = specifications
    .map(spec => ({ spec, key: key(spec).join(' ') }))
    // By bytes, as Rust does it. The order of JavaScript differs for some letters.
    .sort((a, b) => Buffer.compare(Buffer.from(a.key), Buffer.from(b.key)))
    .map(({ spec }) => spec)
  if (times.size > 0) {
    const usual = [...times.values()].sort((a, b) => a - b)[times.size >> 1]
    const nameOf = ({ project, moduleId }) => (project.name ? `[${project.name}] ${toPath(moduleId)}` : toPath(moduleId))
    const order = sorted.map((spec, at) => ({ at, time: Math.max(times.get(nameOf(spec)) ?? usual, 1) })).sort((a, b) => b.time - a.time)
    const parts = Array(shard.count).fill(0)
    const mine = new Set()
    for (const { at, time } of order) {
      const least = parts.indexOf(Math.min(...parts))
      parts[least] += time
      if (least === shard.index - 1) mine.add(at)
    }
    return sorted.filter((_, at) => mine.has(at))
  }
  const size = Math.floor(sorted.length / shard.count)
  const larger = sorted.length % shard.count
  const start = index => index * size + Math.min(index, larger)
  return sorted.slice(start(shard.index - 1), start(shard.index))
}

let lastRun
/** What each project says about `includeTaskLocation`. */
const locations = new Map()

async function run(command) {
  if (sinceLastRun) emit({ type: 'warning', message: 'The tests that Vitest runs do not look at --since-last-run, so all of them run.' })
  const { files, filters, changed, name_pattern, update } = command
  // A small rerun must not decide what a config change runs later.
  lastRun = { ...command, files: [] }
  if (running) await cancel()
  if (name_pattern) vitest.setGlobalTestNamePattern(new RegExp(name_pattern))
  else vitest.resetGlobalTestNamePattern()

  if (update) vitest.enableSnapshotUpdate()
  else vitest.resetSnapshotUpdate()

  // Vitest needs the places of the tests to find one by its line.
  for (const { config } of [vitest, ...vitest.projects]) {
    if (!locations.has(config)) locations.set(config, config.includeTaskLocation)
    config.includeTaskLocation = filters.some(filter => /:\d+$/.test(filter)) || locations.get(config)
  }
  // This also fills the cache that `getModuleSpecifications` reads.
  const wanted = specs => (withoutTypes ? specs.filter(({ pool }) => pool !== 'typescript') : specs)
  const found = wanted(await vitest.globTestSpecifications(files.length > 0 ? [] : filters))
  // `affected` asks Vitest again, which adds the type tests.
  const chosen = changed && files.length === 0 ? wanted(await affected(changed, found, filters)) : found
  const all =
    files.length > 0
      ? files.flatMap(({ path, project = '' }) =>
          vitest.getModuleSpecifications(resolve(root, path)).filter(spec => (spec.project.name || '') === project),
        )
      : shard ? takeShard(chosen) : chosen
  // The parts count every file, so this comes after them.
  const specifications = onlyTypes ? all.filter(({ pool }) => pool === 'typescript') : all
  if (specifications.length === 0) {
    // Vitest reports nothing for an empty run, and milon would wait forever.
    emit({ type: 'run_started', files: [], complete: true })
    const outcome = vitest.config.passWithNoTests || (changed && found.length > 0) ? 'passed' : 'failed'
    emit({ type: 'run_finished', outcome, duration_ms: 0, errors: [] })
    return
  }
  complete = files.length === 0
  await vitest.runTestSpecifications(specifications, files.length + filters.length === 0)
  if (vitest.config.coverage.enabled) finish()
}

async function shutdown() {
  // Node ends with 13 when a teardown never settles and nothing else runs. For Vitest it is fine.
  process.once('exit', code => {
    if (code === 13) process.exitCode = 0
  })
  process.stdin.unref()
  await vitest.close()
  // Vitest reports a failed teardown only through the exit code.
  exit(process.exitCode ?? 0)
}

try {
  const { createVitest, version } = await loadVitest()
  if (Number.parseInt(version) < OLDEST_VITEST) {
    throw new Error(`milon needs Vitest ${OLDEST_VITEST} or newer, found ${version}`)
  }
  // Vitest 5 deprecates the mode argument, but 3 and 4 require it.
  vitest = await createVitest(
    'test',
    { root, watch, ...options, ...(bail !== null && { bail }), ...(coverage && { coverage: { ...options.coverage, enabled: true } }), ...(onlyTypes && { coverage: { enabled: false } }) },
    { plugins: [replaceReporters(reporter)] },
    { stdout: logStream('stdout'), stderr: logStream('stderr') },
  )
  await prepareCoverage()
  prepareTypes()
  if (reports.junit) reports.junit = resolve(vitest.config.root, reports.junit)
  emit({ type: 'ready', protocol: PROTOCOL_VERSION, engine: 'vitest', engine_version: version, reports })

  // A change in the config file replaces the Vite server and forgets the tests.
  vitest.onAfterSetServer(async () => {
    await prepareCoverage()
    prepareTypes()
    if (lastRun) return run(lastRun)
  })

  const input = createInterface({ input: process.stdin })
  input.on('line', line => {
    const command = JSON.parse(line)
    const actions = {
      run: () => run(command),
      update_snapshots: () => vitest.updateSnapshot(),
      cancel,
      shutdown,
    }
    actions[command.type]().catch(error => fatal(error.message))
  })
  // milon died without a shutdown. Do not outlive it.
  input.on('close', () => process.exit(1))
} catch (error) {
  fatal(error.message)
}

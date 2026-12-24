// Makes the coverage report with the project's own provider, in a process of its own that
// starts together with the tests. `reports.mjs` goes in front of it.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

process.execArgv = []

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

let provider
try {
  const { vitest: folder, options, merge } = await next()
  // Before the folder of the report is cleaned, because they can be in it.
  const saved = merge?.map(readSaved)
  const { createVitest } = await import(pathToFileURL(`${folder}/dist/node.js`).href)
  const vitest = await createVitest('test', { root: process.cwd(), watch: false, ...options, coverage: { enabled: true } }, { plugins: [replaceReporters({})] })
  await vitest.initCoverageProvider()
  // Only once it owns the folder of the report. Another run can hold it.
  await vitest.coverageProvider.clean(vitest.config.coverage.clean)
  provider = vitest.coverageProvider
  await provider.onTestRunStart?.([])
  if (saved) {
    const maps = saved.map(it => it.coverage)
    if (saved.some(it => it.untested)) maps.push(await provider.getCoverageMapForUncoveredFiles(maps.flatMap(Object.keys)))
    await provider.mergeReports(maps)
    await provider.cleanAfterRun?.()
    send({ type: 'covered', passed: !process.exitCode })
    await new Promise(() => {})
  }

  const { measured, sources, all_files: allTestsRun, failed, file } = await next()
  if (failed) await provider.onTestFailure?.()
  if (!failed || vitest.config.coverage.reportOnFailure) {
    useCompiled(vitest, JSON.parse(readFileSync(sources, 'utf8')))
    // Before Vitest 5, the provider wants the result itself and not its file.
    for (const { inline, ...result } of measured) {
      provider.onAfterSuiteRun(inline ? { ...result, coverage: JSON.parse(readFileSync(result.coverage, 'utf8')) } : result)
    }
    if (file) keepForMerge(provider, file)
    await provider.reportCoverage(await provider.generateCoverage({ allTestsRun }), { allTestsRun })
  }
  // A missed threshold only sets the exit code.
  send({ type: 'covered', passed: !process.exitCode })
} catch (error) {
  // Vitest frees the folder of the report only after a report that worked.
  await provider?.cleanAfterRun?.().catch(() => {})
  send({ type: 'broken', message: stripVTControlCharacters(String(error?.message ?? error)) })
}

/** Each part can run on another machine, with the project in another folder. */
function readSaved(file) {
  const { root, untested, coverage } = JSON.parse(readFileSync(file, 'utf8'))
  const here = path => (path.startsWith(root) ? process.cwd() + path.slice(root.length) : path)
  return { untested, coverage: Object.fromEntries(Object.values(coverage).map(it => [here(it.path), { ...it, path: here(it.path) }])) }
}

/**
 * V8 counts by position in the code that ran, and that came from Rust. Vite would compile the
 * file again, in its own way.
 */
function useCompiled(vitest, sources) {
  for (const { project: name, environment, modules } of sources) {
    const project = vitest.projects.find(project => (project.name || '') === name)
    const vite = project?.vite.environments[environment]
    if (!vite) continue
    const compile = vite.transformRequest.bind(vite)
    vite.transformRequest = async (url, ...rest) => {
      const module = modules[url]
      // The provider changes the map that it gets.
      return module ? { code: module[0], map: JSON.parse(module[1]) } : compile(url, ...rest)
    }
  }
}

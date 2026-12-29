// Opens a project as Vitest does: with its own Vite, its config and `test.projects`. Everything
// that needs the config starts here, and nothing here is code of Vitest.
import { existsSync, readdirSync, readFileSync, realpathSync, statSync, globSync } from 'node:fs'
import { createHash } from 'node:crypto'
import { builtinModules, createRequire, Module } from 'node:module'
import { availableParallelism } from 'node:os'
import { basename, dirname, join, relative, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

export const clean = value => stripVTControlCharacters(String(value ?? ''))
export const list = value => (value === undefined || value === null ? [] : Array.isArray(value) ? value : [value])
export const slashes = path => path.replaceAll('\\', '/').replace(/^[a-z]:\//, drive => drive.toUpperCase())
const from = (root, path) => slashes(resolve(root, path))

const { env } = process
// The same names are in `probe.rs`.
const CLOUDS = ['TF_BUILD', 'TEAMCITY_VERSION', 'JENKINS_URL', 'CODEBUILD_BUILD_ARN']
// As in Vitest, any text counts, also `false`.
export const inCi = Boolean(env.CI) || CLOUDS.some(name => env[name])

const CONFIGS = ['vitest.config', 'vite.config'].flatMap(name => ['ts', 'mts', 'cts', 'js', 'mjs', 'cjs'].map(type => `${name}.${type}`))
const configIn = folder => {
  const files = readdirSync(folder)
  const name = CONFIGS.find(name => files.includes(name))
  return name && from(folder, name)
}

const NEVER_TESTS = ['**/node_modules/**', '**/.git/**']
const defaults = major => ({
  allowOnly: !inCi,
  isolate: true,
  globals: false,
  environment: 'node',
  clearMocks: major >= 5,
  restoreMocks: false,
  mockReset: false,
  unstubGlobals: false,
  unstubEnvs: false,
  include: ['**/*.{test,spec}.?(c|m)[jt]s?(x)'],
  exclude: NEVER_TESTS,
  typecheck: { checker: 'tsc', include: ['**/*.{test,spec}-d.?(c|m)[jt]s?(x)'], exclude: NEVER_TESTS },
  forceRerunTriggers: ['**/package.json', '**/{vitest,vite}.config.*'],
  reporters: [],
  silent: false,
  css: { include: [] },
  coverage: {
    provider: 'v8',
    enabled: false,
    clean: true,
    reportsDirectory: './coverage',
    exclude: [],
    reportOnFailure: false,
    reporter: ['text', 'html', 'clover', 'json'],
    allowExternal: false,
    excludeAfterRemap: false,
    processingConcurrency: Math.min(20, availableParallelism()),
    skipFull: false,
    watermarks: { statements: [50, 80], functions: [50, 80], branches: [50, 80], lines: [50, 80] },
    autoAttachSubprocess: false,
  },
  fakeTimers: { loopLimit: 10_000, shouldClearNativeTimers: true },
  maxConcurrency: 5,
  dangerouslyIgnoreUnhandledErrors: false,
  taskTitleValueFormatTruncate: 40,
  disableConsoleIntercept: false,
  detectAsyncLeaks: false,
  pool: 'forks',
  testTimeout: 5000,
  hookTimeout: 10_000,
})

const isPlain = value => typeof value === 'object' && value !== null && !Array.isArray(value) && !(value instanceof RegExp) && !(value instanceof Date)
/** Lists and other values of `more` take the place of the ones in `base`. */
function merge(base, more) {
  for (const [key, value] of Object.entries(more ?? {})) {
    if (key === '__proto__' || key === 'constructor' || key === 'prototype') continue
    base[key] = isPlain(value) ? merge(isPlain(base[key]) ? base[key] : {}, value) : value
  }
  return base
}

const parsed = value => {
  try {
    return { value: typeof value === 'string' ? JSON.parse(value) : value }
  } catch {}
}

/** Takes the values of `define` that become variables, because the code of tests stays as it is. */
function takeDefines(define = {}) {
  const variables = {}
  const others = {}
  for (const name of ['process.env', 'process', 'global', 'import.meta.vitest']) delete define[name]
  for (const [key, written] of Object.entries(define)) {
    if (key === 'process.env.NODE_ENV' && written === 'process.env.NODE_ENV') continue
    delete define[key]
    const known = parsed(written)
    const variable = /^(?:import\.meta|process)\.env\.(.*)/s.exec(key)
    if (!known) others[key] = written
    else if (variable) env[variable[1]] = known.value
    else if (key.includes('.')) others[key] = written
    else variables[key] = known.value
  }
  const values = Object.values(others).map(value => (typeof value === 'string' ? value : JSON.stringify(value)))
  const code = Object.keys(others).map((key, at) => {
    const place = key.startsWith('import.meta.env.')
      ? `process.env[${JSON.stringify(key.slice(16))}]`
      : key.startsWith('import.meta.')
        ? `globalThis.__vitest_worker__.metaDefines[${JSON.stringify(key.slice(12))}]`
        : key.split('.').reduce((path, name, index, { length }) => (index === length - 1 ? `${path}[${JSON.stringify(name)}]` : `(${path}[${JSON.stringify(name)}] ||= {})`), 'globalThis')
    return `${place} = values[${at}];`
  })
  // All values come first, because one can read what another one is about to change.
  return { variables, script: code.length > 0 ? `const values = [${values.join(', ')}];\nglobalThis.__vitest_worker__.metaDefines = {};\n${code.join('\n')}\n` : '' }
}

const STYLES = /\.(?:css|less|sass|scss|styl|stylus|pcss|postcss)(?:$|\?)/
/** The names of classes as `graph.rs` makes them. */
const classHash = path => createHash('sha1').update(path).digest('hex').slice(0, 6)

/** What `resolve.external` and `resolve.noExternal` of Vite mean for `server.deps`. */
function packagesIn(value, folders) {
  if (value === true || (Array.isArray(value) && value.includes(true))) return true
  const escape = text => text.replace(/[$()*+.?[\\\]^{|}]/g, String.raw`\$&`)
  return list(value || undefined).map(it =>
    typeof it === 'string' && it.includes('*') ? new RegExp(`(${folders.map(escape).join('|')})${escape(it).replaceAll(String.raw`\*`, String.raw`[\w/.-]+`)}`) : it,
  )
}

/** The worker has its own of these. The same list is in `graph.rs` and `worker.mjs`. */
export const OWN = ['vitest', 'vitest/suite', 'vitest/environments', '@vitest/runner', '@vitest/spy']

const EXPORTED_CALL = /\bexport\s+(?:default|const|let|var)\b[^\n]*\b(?:vi|vitest)\s*\.\s*(?:mock|unmock|hoisted)\b/
/** `mocks.rs` moves the calls of a file that Vite compiled, when its exports look like all others. */
function refuseExported(statements) {
  for (const { type, declaration } of statements) {
    let call = type === 'ExportDefaultDeclaration' ? declaration : type === 'ExportNamedDeclaration' ? declaration?.declarations?.[0].init : undefined
    if (call?.type === 'AwaitExpression') call = call.argument
    const { object, property } = call?.callee ?? {}
    if (!/^(?:vi|vitest)$/.test(object?.name) || !/^(?:mock|unmock|hoisted)$/.test(property?.name)) continue
    const method = `${object.name}.${property.name}`
    throw new SyntaxError(
      property.name === 'hoisted'
        ? 'Cannot export hoisted variable. You can control hoisting behavior by placing the import from this file first.'
        : `Cannot export the result of "${method}". Remove export declaration because "${method}" doesn't return anything.`,
    )
  }
}

const OTHER_NAME = /\bvi\s+as\b|\*\s*as\b[^\n]*['"]vitest['"]/
/**
 * Vitest moves `vi.mock()` only when it is written like that. `other.mock()` becomes
 * `other["mock"]()`, because after the compiler both look the same to `mocks.rs`.
 */
function keepOtherNames(code, program) {
  const found = []
  const visit = node => {
    if (!node || typeof node !== 'object') return
    if (Array.isArray(node)) return node.forEach(visit)
    const { object, property, computed } = node.type === 'CallExpression' ? node.callee : {}
    if (!computed && /^(?:mock|unmock|hoisted)$/.test(property?.name) && !/^(?:vi|vitest)$/.test(object.name)) found.push([object.end, property])
    Object.values(node).forEach(visit)
  }
  visit(program.body)
  if (found.length === 0) return
  for (const [start, { end, name }] of found.sort(([a], [b]) => b - a)) code = `${code.slice(0, start)}["${name}"]${code.slice(end)}`
  return { code, map: null }
}

/** What Vitest adds to the Vite of a project. `change` is the first to see the config as written. */
function plugins({ start, vite, change, folder, prepare, forNode }) {
  let test
  let root
  const inline = []
  const external = []
  const wantsStyle = id => (typeof test.css === 'boolean' ? test.css : !list(test.css?.exclude).some(it => it.test(id)) && list(test.css?.include).some(it => it.test(id)))
  const serverConditions = vite.defaultServerConditions?.filter(name => name !== 'module') ?? ['node']
  return [
    {
      name: 'vitest:milon:first',
      enforce: 'pre',
      config: {
        order: 'pre',
        handler(config) {
          if (folder) {
            config.root = config.root ? resolve(folder, config.root) : folder
            if (config.test?.root) config.test.root = resolve(folder, config.test.root)
          }
          config.test = change(config.test ?? {})
          return { server: { hmr: false, open: false } }
        },
      },
    },
    {
      name: 'vitest:milon:config',
      enforce: 'pre',
      config(config) {
        const { alias } = config.test
        delete config.test.alias
        const defaultResolve = { mainFields: [], conditions: serverConditions }
        // Only for the compiler that this Vite has. The other name would hide the JSX settings.
        if (vite.rolldownVersion) {
          if (config.oxc !== false) (config.oxc ??= {}).target ??= 'node22'
        } else if (config.esbuild !== false) Object.assign((config.esbuild ??= {}), { target: config.esbuild.target ?? 'node22', sourcemap: 'external', legalComments: 'inline' })
        const strategy = config.test.css?.modules?.classNameStrategy ?? 'stable'
        const generateScopedName = (name, file) => (strategy === 'non-scoped' ? name : `_${name}_${classHash(slashes(relative(root, file)))}`)
        return {
          define: { 'process.env.NODE_ENV': 'process.env.NODE_ENV' },
          resolve: { ...defaultResolve, alias },
          environments: { ssr: { resolve: defaultResolve } },
          ...(strategy !== 'scoped' && { css: { modules: { generateScopedName } } }),
        }
      },
      configResolved(config) {
        root = config.root
      },
    },
    {
      name: 'vitest:milon:last',
      enforce: 'post',
      config: {
        order: 'post',
        handler(config) {
          test = config.test
          const folders = [...list(test.deps?.moduleDirectories), ...(env.VITEST_MODULE_DIRECTORIES || env.npm_config_VITEST_MODULE_DIRECTORIES || '').split(',').filter(Boolean)]
          ;(test.deps ??= {}).moduleDirectories = [...new Set([...folders.map(it => `/${it.replace(/^\/|\/$/g, '')}/`), '/node_modules/'])]
          const { variables, script } = takeDefines(config.define)
          test.defines = variables
          test.definesScript = script
          config.environments ??= {}
          for (const name of new Set([...Object.keys(config.environments), 'client', 'ssr'])) {
            const environment = (config.environments[name] ??= {})
            Object.assign((environment.dev ??= {}), { moduleRunnerTransform: true, preTransformRequests: false })
            environment.keepProcessEnv = true
          }
          // Vite leaves out a `null` that a plugin returns, and would watch the files.
          ;(config.server ??= {}).watch = null
          const at = slashes(resolve(start, test.root || config.root || ''))
          return {
            base: '/',
            root: at,
            cacheDir: join(at, 'node_modules/.vite/milon'),
            server: { middlewareMode: true, ws: false, preTransformRequests: false, fs: { strict: false } },
            build: { emptyOutDir: false },
          }
        },
      },
      configEnvironment: {
        order: 'post',
        handler(_, config) {
          const { noExternal, external: outside } = (config.resolve ??= {})
          const folders = test.deps.moduleDirectories
          inline.push(...[packagesIn(noExternal, folders)].flat())
          if (outside !== true) external.push(...packagesIn(outside, folders))
          config.optimizeDeps = { noDiscovery: true, include: [], entries: [] }
          if (forNode) return
          // Everything goes through the plugins, and the worker knows what to give to Node.js.
          Object.assign(config.resolve, { external: builtinModules.flatMap(it => (it.startsWith('node:') ? [it] : [it, `node:${it}`])), noExternal: true })
        },
      },
      configResolved: {
        order: 'pre',
        handler(config) {
          const deps = ((config.test.server ??= {}).deps ??= {})
          if (inline.includes(true)) deps.inline = true
          else if (deps.inline !== true && inline.length > 0) deps.inline = [...list(deps.inline), ...inline]
          if (external.length > 0) deps.external = [...list(deps.external), ...external]
        },
      },
    },
    {
      name: 'vitest:milon:modules',
      enforce: 'pre',
      resolveId(id) {
        if (OWN.includes(id) && !forNode) return { id, external: true }
        if (/^@?vitest\//.test(id)) return this.resolve(id, join(root, 'index.html'), { skipSelf: true })
      },
      transform(_, id) {
        if (STYLES.test(id) && !wantsStyle(id)) return { code: '' }
      },
    },
    {
      name: 'vitest:milon:styles',
      enforce: 'post',
      transform(code, id) {
        if (STYLES.test(id) && !wantsStyle(id)) {
          if (!/\.module\.[a-z]+(?:$|\?)/.test(id) || /[?&]inline(?:&|$)/.test(id)) return { code: 'export default ""' }
          const plain = test.css?.modules?.classNameStrategy === 'non-scoped'
          const hash = classHash(slashes(relative(root, id)))
          return { code: `export default new Proxy(Object.create(null), { get(_, style) { return ${plain ? 'style' : `\`_\${style}_${hash}\``} } })` }
        }
        if (!forNode && EXPORTED_CALL.test(code)) refuseExported(this.parse(code).body)
        if (!forNode && OTHER_NAME.test(code)) return keepOtherNames(code, this.parse(code))
        // In a page, files have the address of the page, which `import.meta.url` is not.
        if (this.environment?.name === 'client' && code.includes('new URL') && code.includes('import.meta.url')) {
          return { code: code.replace(/(\bnew\s+URL\s*\(\s*(?:'[^']+'|"[^"]+"|`[^`]+`)\s*,\s*(?:'' \+ )?)import\.meta\.url(\s*(?:,\s*)?\))/g, '$1self.location$2'), map: null }
        }
      },
    },
    ...list(prepare),
  ]
}

const workers = value => (/%\s*$/.test(value) ? Math.max(1, Math.min(availableParallelism(), Math.round((Number.parseInt(value) / 100) * availableParallelism()))) : Number(value))

function checkTags(tags) {
  const seen = new Set()
  for (const { name, priority, ...tag } of tags) {
    if (!name || typeof name !== 'string') throw new Error(`Each tag defined in "test.tags" must have a "name" property, received: ${JSON.stringify({ name, priority, ...tag })}`)
    const wrong = seen.has(name)
      ? 'is already defined in "test.tags". Tag names must be unique.'
      : /\s/.test(name)
        ? 'is invalid. Tag names cannot contain spaces.'
        : /[!()*|&]/.test(name)
          ? 'is invalid. Tag names cannot contain "!", "*", "&", "|", "(", or ")".'
          : /^(?:and|or|not)$/i.test(name) && 'is invalid. Tag names cannot be a logical operator like "and", "or", "not".'
    if (wrong) throw new Error(`Tag name "${name}" ${wrong}`)
    if (priority != null && (typeof priority !== 'number' || priority < 0)) throw new TypeError(`Tag "${name}": priority must be a non-negative number.`)
    seen.add(name)
  }
}

/** Fills in what the config leaves open, and refuses what cannot be right. */
function settle(written, vite, major, above) {
  const test = merge(merge({}, defaults(major)), written)
  test.root = vite.root
  if (above) test.coverage = above.coverage
  if (!statSync(test.root, { throwIfNoEntry: false })?.isDirectory()) throw new Error(`Root path does not exist or is not a directory: ${test.root}`)
  if ('workspace' in test) throw new Error('The `test.workspace` option was removed in Vitest 4. Please, migrate to `test.projects` instead. See https://vitest.dev/guide/projects for examples.')
  if (test.environment === 'browser') throw new Error('Looks like you set "test.environment" to "browser". To enable Browser Mode, use "test.browser.enabled" instead.')
  if (typeof test.retry?.condition === 'function') test.retry = { ...test.retry, condition: undefined }
  if (test.pool && typeof test.pool !== 'string') test.pool = test.pool.name
  checkTags((test.tags = list(test.tags)))
  const { name } = test
  test.name = typeof name === 'string' ? name : (name?.label ?? '')
  // A path from the project folder, or a package.
  const file = path => {
    try {
      return slashes(createRequire(join(test.root, 'x.js')).resolve(path))
    } catch {
      return from(test.root, path)
    }
  }
  for (const key of ['setupFiles', 'globalSetup', 'snapshotSerializers']) test[key] = list(test[key]).map(file)
  if (typeof test.diff === 'string') test.diff = file(test.diff)
  test.maxWorkers = env.VITEST_MAX_WORKERS ? Number.parseInt(env.VITEST_MAX_WORKERS) : test.fileParallelism === false ? 1 : test.maxWorkers ? workers(test.maxWorkers) : above ? above.maxWorkers : Math.max(availableParallelism() - 1, 1)
  if (test.maxConcurrency === 0) test.maxConcurrency = 5
  if (['vmForks', 'vmThreads', 'typescript'].includes(test.pool)) test.isolate = false
  if (test.testNamePattern && !(test.testNamePattern instanceof RegExp)) test.testNamePattern = new RegExp(test.testNamePattern)
  // As in Vitest, `--exclude` adds to the list of the root config. Projects without a list of
  // their own share the usual one with it.
  if (test.cliExclude) test.exclude = [...test.exclude, ...test.cliExclude]
  test.usualExclude = written.exclude === undefined ? test.exclude : NEVER_TESTS
  if (above && written.exclude === undefined) test.exclude = above.usualExclude
  if (test.changed) test.passWithNoTests ??= true
  const { compareKeys } = test.snapshotFormat ?? {}
  if (typeof compareKeys === 'function') throw new TypeError('"snapshotFormat.compareKeys" function is not supported.')
  const update = test.update || env.UPDATE_SNAPSHOT
  test.snapshotOptions = {
    expand: test.expandSnapshotDiff ?? false,
    snapshotFormat: { ...test.snapshotFormat, ...(test.snapshotFormat?.plugins && { plugins: [] }) },
    updateSnapshot: ['all', 'new', 'none'].includes(update) ? update : update ? 'all' : inCi ? 'none' : 'new',
  }
  const sequence = (test.sequence = { ...test.sequence })
  const { shuffle } = sequence
  test.shufflesFiles = !!(isPlain(shuffle) ? shuffle.files : shuffle)
  if (isPlain(shuffle)) sequence.shuffle = shuffle.tests
  test.hasSeed = sequence.seed !== undefined
  sequence.groupOrder ??= 0
  sequence.hooks ??= 'stack'
  sequence.seed ??= Date.now()
  if (!above) settleCoverage(test, vite)
  else test.coverage.exclude.push(...ownFiles(test))
  return test
}

/** Tests and setup files are no code to measure. */
const ownFiles = ({ root, setupFiles, include, coverage }) => [...setupFiles.map(file => `${coverage.allowExternal ? '**/' : ''}${slashes(relative(root, file))}`), ...include.filter(it => !it.startsWith('!'))]

function settleCoverage(test, vite) {
  const { coverage, root } = test
  coverage.reporter = Array.isArray(coverage.reporter) ? coverage.reporter.map(it => (Array.isArray(it) ? [it[0], it[1] ?? {}] : [it, {}])) : [[coverage.reporter, {}]]
  if (coverage.changed === undefined && test.changed !== undefined) coverage.changed = test.changed
  if (coverage.enabled && coverage.reportsDirectory) {
    const folder = resolve(root, coverage.reportsDirectory)
    if (folder === resolve(root) || folder === process.cwd()) throw new Error(`You cannot set "coverage.reportsDirectory" as ${folder}. Vitest needs to be able to remove this directory before test run`)
  }
  coverage.include &&= coverage.include.map(it => (/[*?{[(!]/.test(it) ? it : `${it.replace(/\/$/, '')}/**`))
  coverage.exclude = [...coverage.exclude, ...ownFiles(test), vite.configFile && slashes(vite.configFile), ...CONFIGS, '**/virtual:*', '**/__x00__*', '**/node_modules/**'].filter(it => typeof it === 'string')
}

/** `--inspect` and `--inspect-brk`: `true`, a port, a host or `host:port`. */
function debuggerFor({ inspect, inspectBrk, inspector, maxWorkers }) {
  const address = inspect || inspectBrk
  if (!address) return
  if (maxWorkers !== 1) throw new Error(`You cannot use --inspect${inspectBrk ? '-brk' : ''} without "--no-file-parallelism"`)
  if (/https?:\//.test(address)) throw new Error(`Inspector host cannot be a URL. Use "host:port" instead of "${address}"`)
  const [host, port] = typeof address === 'number' ? [undefined, address] : address === true ? [] : address.split(':')
  return { host, port: port && (Number(port) || 9229), waits: inspector?.waitForDebugger ?? !!inspectBrk, stops: !!inspectBrk }
}

const NOT_INHERITED = ['name', 'projects', 'root']
/** Options of the command line that the projects get too. */
const FOR_PROJECTS = 'logHeapUsage detectAsyncLeaks allowOnly sequence testTimeout pool update globals expandSnapshotDiff disableConsoleIntercept retry repeats testNamePattern passWithNoTests bail isolate printConsoleTrace fileParallelism maxWorkers tagsFilter'.split(' ')

const wildcard = text => new RegExp(`^${text.split('*').map(part => part.replace(/[$()*+.?[\\\]^{|}]/g, String.raw`\$&`)).join('.*')}$`, 'i')
function isWanted(filter, names, major) {
  const matches = pattern => names.some(name => wildcard(pattern).test(name))
  // In Vitest 4, `!a` and `!b` together leave nothing out: `b` is not `a`.
  if (major < 5) return filter.length === 0 || filter.some(it => (it.startsWith('!') ? !matches(it.slice(1)) : matches(it)))
  const wanted = filter.filter(it => !it.startsWith('!'))
  return !filter.some(it => it.startsWith('!') && matches(it.slice(1))) && (wanted.length === 0 || wanted.some(matches))
}

/** Finds what `test.projects` lists: configs written in place, files, and folders. */
async function findProjects(definitions, { config, vite }) {
  const here = config.root
  const inline = []
  const files = []
  const add = path => {
    if (statSync(path).isDirectory()) files.push(configIn(path) ?? `${path.replace(/\/$/, '')}/`)
    else if (/^vite(?:st)?(?:\.[\w-]+)?\.config\./.test(basename(path))) files.push(path)
    else throw new Error(`The file "${slashes(relative(here, path))}" must start with "vitest.config"/"vite.config" or match the pattern "(vitest|vite).*.config.*" to be a valid project config.`)
  }
  const globs = []
  for (const definition of definitions) {
    if (typeof definition !== 'string') inline.push(await (typeof definition === 'function' ? definition({ command: 'serve', mode: vite.mode, isPreview: false, isSsrBuild: false }) : definition))
    else {
      const path = definition.replace('<rootDir>', () => here)
      if (/[*?{[(]|^!/.test(path)) globs.push(path)
      else if (existsSync(resolve(here, path))) add(from(here, path))
      else throw new Error(`Projects definition references a non-existing file or a directory: ${from(here, path)}`)
    }
  }
  const wanted = globs.filter(it => !it.startsWith('!'))
  if (wanted.length > 0) {
    const exclude = [...globs.filter(it => it.startsWith('!')).map(it => it.slice(1).replace(/^\.\//, '')), '**/node_modules/**', '**/*.timestamp-*', '**/.DS_Store']
    const found = globSync(wanted.map(it => it.replace(/^\.\//, '').replace(/(^|\/)\*(?=\/|$)/g, '$1{*,.*}')), { cwd: here, exclude })
    for (const path of found.sort()) add(from(here, path))
  }
  // Configs come before folders without one, as in Vitest.
  const isFolder = path => path.endsWith('/')
  return { inline, files: [...new Set(files)].sort((a, b) => isFolder(a) - isFolder(b)) }
}

function nameOf(name, place, above) {
  let label = typeof name === 'string' ? name : name?.label
  if (!label) {
    if (typeof place === 'number') label = String(place)
    else {
      const folder = place.endsWith('/') ? place.slice(0, -1) : dirname(place)
      if (existsSync(`${folder}/package.json`)) label = JSON.parse(readFileSync(`${folder}/package.json`, 'utf8')).name
      if (typeof label !== 'string' || !label) label = basename(folder)
    }
  }
  return above ? `${above} (${label})` : label
}

const forPlainDiff = 'aAnnotation aIndicator bAnnotation bIndicator commonIndicator contextLines emptyFirstOrLastLinePlaceholder expand includeChangeCounts omitAnnotationLines printBasicPrototype maxDepth truncateThreshold truncateAnnotation'.split(' ')

/** What a worker has to know of the config. */
function forWorker({ config, vite }, above, major, version) {
  const { diff, sequence, snapshotOptions } = config
  const names = 'environmentOptions chaiConfig taskTitleValueFormatTruncate setupFiles allowOnly testTimeout testNamePattern hookTimeout clearMocks mockReset restoreMocks unstubEnvs unstubGlobals maxConcurrency pool expect snapshotSerializers retry repeats disableConsoleIntercept root name globals passWithNoTests fakeTimers defines tagsFilter isolate maxWorkers bail logHeapUsage'
  return {
    ...Object.fromEntries(names.split(' ').map(name => [name, config[name]])),
    diff: isPlain(diff) ? Object.fromEntries(forPlainDiff.filter(name => diff[name] !== undefined).map(name => [name, diff[name]])) : diff,
    deps: { interopDefault: config.deps.interopDefault },
    snapshotOptions: { updateSnapshot: above.snapshotOptions.updateSnapshot, snapshotFormat: above.snapshotOptions.snapshotFormat, expand: snapshotOptions.expand },
    sequence: { shuffle: sequence.shuffle, concurrent: sequence.concurrent, seed: above.sequence.seed, hooks: sequence.hooks, setupFiles: sequence.setupFiles },
    detectAsyncLeaks: above.detectAsyncLeaks,
    includeTaskLocation: config.includeTaskLocation ?? above.includeTaskLocation,
    printConsoleTrace: config.printConsoleTrace ?? above.printConsoleTrace,
    env: { ...above.env, ...vite.env, ...config.env },
    definesScript: config.definesScript,
    tags: config.tags,
    strictTags: config.strictTags ?? true,
    debugger: debuggerFor(above),
    major,
    version,
  }
}

/** Answers a config that imports `vitest/config` where Vitest is not installed. */
function answerConfig(vite) {
  const test = defaults(5)
  const parts = { configDefaults: test, coverageConfigDefaults: test.coverage, defaultInclude: test.include, defaultExclude: test.exclude, defaultBrowserPort: 23315 }
  const code = [
    `export { mergeConfig } from ${JSON.stringify(vite)}`,
    'export const defineConfig = config => config',
    'export const defineProject = defineConfig',
    ...Object.entries(parts).map(([name, value]) => `export const ${name} = ${JSON.stringify(value)}`),
  ]
  const url = `data:text/javascript,${encodeURIComponent(code.join('\n'))}`
  // Windows also starts with a Node.js older than 22.15. Then such a config needs Vitest.
  Module.registerHooks?.({ resolve: (name, context, next) => (name === 'vitest/config' ? { url, shortCircuit: true } : next(name, context)) })
  // Vite looks for the package before Node.js asks here, and warns that it is missing.
  const { warn } = console
  console.warn = (...args) => String(args[0]).includes("'vitest/config'") || warn(...args)
}

export class NoVite extends Error {}

/** The project's Vitest, and the Vite that it uses. Without Vitest, the rules are the ones of 5. */
export async function installed(root) {
  const fromRoot = createRequire(resolve(root, 'x.js'))
  let found
  try {
    found = fromRoot.resolve('vitest/package.json')
  } catch {
    let folder
    try {
      folder = dirname(fromRoot.resolve('vite/package.json'))
    } catch {
      throw new NoVite(`Vite is not installed in ${root}. Run milon inside a package that uses Vitest or Vite, or install it with: npm install -D vite`)
    }
    const vite = pathToFileURL(join(folder, 'dist/node/index.js')).href
    answerConfig(vite)
    return { folder: slashes(realpathSync(root)), version: '5.1.2', vite: await import(vite) }
  }
  const folder = slashes(realpathSync(dirname(found)))
  const { version } = JSON.parse(readFileSync(`${folder}/package.json`, 'utf8'))
  const vite = createRequire(`${folder}/package.json`).resolve('vite/package.json')
  return { folder, version, vite: await import(pathToFileURL(join(dirname(vite), 'dist/node/index.js')).href) }
}

/**
 * Reads the config of a project. With `serve`, each project also has a server of Vite that
 * compiles its files, and with `forNode` it leaves packages to Node.js. `prepare` adds plugins.
 */
export async function open({ root, options = {}, serve = false, forNode = false, prepare }) {
  const { folder, version, vite } = await installed(root)
  const major = Number.parseInt(version)
  const servers = []
  const files = new Set()
  const load = async (inline, settings) => {
    const all = { logLevel: 'silent', mode: options.mode || 'test', ...inline, plugins: [...list(inline.plugins), ...plugins({ start: root, vite, prepare, forNode, ...settings })] }
    const server = serve ? await vite.createServer(all) : undefined
    if (server) servers.push(server)
    const config = server?.config ?? (await vite.resolveConfig(all, 'serve'))
    for (const file of [config.configFile, ...(config.configFileDependencies ?? [])]) if (file) files.add(file)
    return { vite: config, server }
  }
  const close = () => Promise.all(servers.map(server => server.close()))
  try {
    let folderOfConfig = resolve(options.root ?? root)
    // Before Vitest 5, a folder above can have it.
    if (major < 5) while (!configIn(folderOfConfig) && dirname(folderOfConfig) !== folderOfConfig) folderOfConfig = dirname(folderOfConfig)
    const written = options.config === false ? false : options.config ? from(root, options.config) : (configIn(folderOfConfig) ?? false)
    // As they are written, because the engine makes reports of its own.
    let reporters
    const change = test => {
      merge(test, options)
      reporters = { reporters: test.reporters, outputFile: test.outputFile }
      test.reporters = []
      return test
    }
    const first = await load({ configFile: written }, { change })
    const above = settle(first.vite.test ?? {}, first.vite, major)
    const main = { ...first, config: above, name: above.name, isRoot: true }
    const forProjects = Object.fromEntries(FOR_PROJECTS.filter(name => name in options).map(name => [name, options[name]]))

    const openAll = async (definitions, parent, ancestors, chain) => {
      const { inline, files } = await findProjects(definitions, parent)
      const one = async (settings, own, place) => {
        const isInline = typeof place === 'number'
        const inherits = isInline && (own.extends === undefined ? major >= 5 : own.extends !== false)
        const change = test => {
          merge(test, forProjects)
          test.reporters = []
          if (!isInline) return test
          if (own.test?.tags) test.tags = own.test.tags
          // The setup of the root already runs, but nothing else runs the one of another config.
          const isMain = (inherits && typeof own.extends !== 'string' && parent.isRoot) || (settings.configFile && slashes(settings.configFile) === main.vite.configFile)
          for (const key of isMain && major >= 5 ? [...NOT_INHERITED, 'globalSetup'] : NOT_INHERITED) {
            if (own.test?.[key] === undefined) delete test[key]
            else test[key] = own.test[key]
          }
          return test
        }
        const loaded = await load(settings, { change, folder: isInline ? undefined : place.endsWith('/') ? place : dirname(place) })
        for (const [key, value] of Object.entries(parent.vite.env)) loaded.vite.env[key] ??= value
        const test = loaded.vite.test ?? {}
        test.name = nameOf(test.name, place, ancestors.at(-1))
        const config = settle(test, loaded.vite, major, above)
        return { ...loaded, config, name: config.name, ancestors }
      }
      const starts = inline.map((own, index) => () => {
        const { extends: base, test: { root: testRoot, ...test } = {}, ...others } = own
        const inherited = base === undefined ? major >= 5 : base === true
        const configFile = typeof base === 'string' ? resolve(parent.config.root, base) : inherited ? parent.vite.configFile || false : false
        const at = testRoot ?? own.root
        return one({ ...others, test, root: at ? resolve(parent.config.root, at) : parent.config.root, configFile, mode: own.test?.mode || own.mode || parent.vite.mode }, own, index)
      })
      for (const file of files) {
        starts.push(async () => {
          if (parent.vite.configFile && slashes(parent.vite.configFile) === file) return parent
          return one({ configFile: file.endsWith('/') ? false : file, mode: parent.vite.mode }, {}, file)
        })
      }
      const found = []
      // One after another, because configs change the variables of the process.
      for (const start of starts) {
        const project = await start()
        const inner = project.config.projects
        if (project === parent || inner === undefined || major < 5) {
          found.push(project)
          continue
        }
        const file = realpathSync(project.vite.configFile)
        const shown = path => `"${slashes(relative(above.root, path))}"`
        if (chain.includes(file)) throw new Error(`Found a circular "projects" definition: ${[...chain, file].map(shown).join(' -> ')}. Make sure your configuration is correct.`)
        const children = await openAll(inner, project, [...ancestors, project.name], [...chain, file])
        if (children.length === 0) throw new Error(`No projects were found in ${shown(file)}. Make sure your configuration is correct.`)
        found.push(...children)
      }
      return found
    }

    const definitions = above.projects
    let projects = definitions === undefined ? [main] : await openAll(definitions, main, [], main.vite.configFile ? [realpathSync(main.vite.configFile)] : [])
    const names = new Map()
    for (const project of projects) {
      const same = names.get(project.name)
      if (same) {
        const file = it => (it.vite.configFile && it.vite.configFile !== main.vite.configFile ? slashes(relative(above.root, it.vite.configFile)) : '')
        throw new Error(`Project name "${project.name}"${file(project) && ` from "${file(project)}"`} is not unique.${file(same) && ` The project is already defined by "${file(same)}".`} All projects should have unique names. Make sure your configuration is correct.`)
      }
      names.set(project.name, project)
    }
    const filter = list(above.project)
    projects = projects.filter(({ name, ancestors = [] }) => isWanted(filter, [name, ...ancestors], major))
    if (projects.length === 0) throw new Error(`No projects were found. Make sure your configuration is correct. ${filter.length > 0 ? `The filter matched no projects: ${filter.join(', ')}. ` : ''}The projects definition: ${JSON.stringify(definitions ?? [])}.`)
    for (const project of projects) project.forWorker = forWorker(project, above, major, version)
    return { folder, version, major, module: vite, root: main, projects, files: [...files], reporters, close }
  } catch (error) {
    await close()
    throw error
  }
}

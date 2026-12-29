// Runs once per config change. The config is JavaScript, so `config.mjs` reads it, and this
// prints the parts that the native engine needs. The answer is cached.
import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { serialize } from 'node:v8'
import { clean, installed, list, NoVite, open } from './config.mjs'

process.execArgv = []

const root = process.cwd()
const environment = { ...process.env }
const options = JSON.parse(process.argv[2])
const write = value => process.stdout.write(`\n\x1e${JSON.stringify(value)}\n`, () => process.exit(0))

// Plugins that only do what the Rust side already does, or that do nothing in a test.
const COVERED = [
  /^vite:/,
  /^vitest(:|$)/,
  /^@vitest\//,
  /^builtin:/,
  /^native:/,
  /^rolldown:/,
  /^alias$/,
  /^commonjs$/,
  /^@tailwindcss\/vite/,
  /^vite-tsconfig-paths/,
  /^tsconfig-paths/,
]
// These start with `vite:` but compile code of their own.
const COMPILERS = /^vite:(vue|svelte|solid|preact|legacy|mdx|marko|react-compiler)/

// Plugins that leave every other file alone.
const OWN_FILES = [
  [/^vite:vue$/, '\\.vue(\\?|$)'],
  [/^vite-plugin-svelte/, '\\.svelte(\\.[jt]s)?(\\?|$)'],
]

const HOOKS = ['resolveId', 'load', 'transform']

/**
 * Whether what Vite compiled can be kept on disk. An unknown plugin can read any file or
 * variable, and so can code that the config gives to the plugin of Vue or Svelte.
 */
function keepsVite(files, root, configs) {
  if (files === '') return false
  if (files === null) return true
  const text = configs.map(file => readFileSync(file, 'utf8')).join('\n')
  if (/\b(nodeTransforms|directiveTransforms|preprocessOptions|compiler)\b/.test(text)) return false
  if (!files.includes('svelte')) return true
  // Only without options it is certain that there is no preprocessor.
  const calls = [...text.matchAll(/\bsvelte(?:kit)?\(\s*(\)?)/g)]
  if (calls.length === 0 || calls.some(([, closed]) => !closed)) return false
  const config = ['js', 'mjs', 'ts', 'mts'].map(kind => `${root}/svelte.config.${kind}`).find(existsSync)
  if (!config) return true
  const imports = [...readFileSync(config, 'utf8').matchAll(/(?:\bfrom|\bimport|\brequire\()\s*\(?\s*['"]([^'"]+)['"]/g)]
  return imports.every(([, name]) => /^@sveltejs\//.test(name)) && !/\benv\b/.test(readFileSync(config, 'utf8'))
}

/** Which files only the project's own Vite can compile, as an expression for their ids. */
async function viteFiles({ vite, test, module }) {
  const plugins = vite.plugins.filter(({ name, ...hooks }) => HOOKS.some(hook => hooks[hook]) && (COMPILERS.test(name) || !COVERED.some(pattern => pattern.test(name))))
  const own = plugins.map(({ name }) => OWN_FILES.find(([pattern]) => pattern.test(name))?.[1])
  // Any other plugin can change any file.
  if (own.includes(undefined)) return ''
  if (Object.entries(vite.define ?? {}).some(([key, value]) => key !== value)) return ''
  // The engine only looks at the length, which a single expression does not have.
  if (test.css?.include instanceof RegExp) return ''
  if (vite.json?.namedExports === false || vite.json?.stringify === true) return ''
  if (vite.build?.dynamicImportVarsOptions?.include?.length > 0) return ''
  if (vite.resolve.alias.some(({ customResolver }) => customResolver)) return ''
  if (compilerSetting(vite) || (await customCompiler({ config: vite, module }))) return ''
  return own.length > 0 ? [...new Set(own)].join('|') : null
}

function blockers(test) {
  if (test.browser?.enabled) return 'browser mode'
  // Then no other test runs.
  if (test.typecheck?.enabled && test.typecheck.only) return 'typecheck.only'
  if (test.benchmark?.enabled) return 'benchmarks'
  if (typeof test.onUnhandledError === 'function') return 'onUnhandledError'
  // Before `isolate`, which these pools turn off by themselves.
  if (!['forks', 'threads', undefined].includes(test.pool)) return `the pool "${test.pool}"`
  if (test.isolate === false) return 'isolate: false'
  if (typeof test.resolveSnapshotPath === 'function') return 'resolveSnapshotPath'
  if (test.runner) return 'a runner of its own'
  if (test.snapshotEnvironment) return 'snapshotEnvironment'
  if (test.deps?.interopDefault === false) return 'deps.interopDefault: false'
  if (test.injectCjsGlobals === false) return 'injectCjsGlobals: false'
  if (test.experimental?.viteModuleRunner === false) return 'viteModuleRunner: false'
}

function coverageBlocker({ provider, autoAttachSubprocess, changed }, { vcsProvider = 'git' } = {}) {
  // Istanbul puts its counters in the code while Vite compiles it.
  if (provider !== 'v8') return `coverage with ${provider}`
  if (autoAttachSubprocess) return 'coverage.autoAttachSubprocess'
  if (changed && vcsProvider !== 'git') return 'coverage.changed with a vcsProvider of its own'
  return null
}

// Settings of Vite's compiler that the Rust one does not read. `jsxOptions` reads the ones
// for JSX, and Vitest itself sets the target.
function compilerSetting(vite) {
  for (const name of ['oxc', 'esbuild']) {
    const options = vite[name]
    if (!options) continue
    for (const key of ['define', 'inject', 'jsxInject', 'banner', 'footer', 'drop', 'dropLabels', 'assumptions', 'decorator', 'typescript']) {
      const value = options[key]
      if (value && (typeof value !== 'object' || Object.keys(value).length > 0)) return `${name}.${key}`
    }
    // Vite 8 gives these names to Oxc, which does not do what they say.
    if (typeof options.jsx === 'string' && (name === 'oxc' || options.jsx === 'preserve')) return `${name}.jsx: "${options.jsx}"`
    // Only targets this old change what the code does.
    if ([options.target ?? []].flat().some(target => /^es(3|5|6|20(1\d|2[01]))$/i.test(target))) return `${name}.target`
  }
}

// @vitejs/plugin-react and its SWC variant share their names with plugins that change
// nothing, so only their own behaviour tells whether they run Babel or SWC plugins.
async function customCompiler({ config, module }) {
  const root = config.root
  const babel = config.plugins.find(({ name }) => name === 'vite:react-babel')
  const transform = babel?.transform?.handler ?? babel?.transform
  if (transform) {
    // Newer versions have no transform at all, and older ones return nothing without Babel plugins.
    const context = { environment: { name: 'ssr', config: { consumer: 'server' } }, warn() {}, error(error) { throw error } }
    const sample = 'const a: number = 1\nexport const b = () => <p>{a}</p>\n'
    if (await transform.call(context, sample, `${root}/milon-sample.tsx`, { ssr: true })) return 'Babel plugins in @vitejs/plugin-react'
  }
  if (config.plugins.some(({ name }) => name === 'vite:react-swc')) {
    // With `plugins`, the SWC variant of the build compiles by itself. Vite drops it here,
    // so it is read from the config as written.
    const loaded = config.configFile ? await module.loadConfigFromFile({ command: 'serve', mode: 'test' }, config.configFile, root, 'silent') : null
    const written = await flatten([loaded?.config.plugins, config.inlineConfig?.plugins])
    if (written.some(plugin => plugin.name === 'vite:react-swc' && plugin.apply === 'build' && plugin.transform)) return 'plugins in @vitejs/plugin-react-swc'
  }
}

async function flatten(plugins) {
  const value = await plugins
  if (Array.isArray(value)) return (await Promise.all(value.map(flatten))).flat()
  return value ? [value] : []
}

const pattern = value =>
  value instanceof RegExp ? { source: value.source, flags: value.flags } : { text: String(value) }

// Vite adds `development|production`, and leaves the choice to whoever resolves.
function conditionsFor(vite, names = []) {
  const mode = vite.isProduction ? 'production' : 'development'
  return names.filter(name => name === mode || !['production', 'development'].includes(name)).map(name => (name === 'development|production' ? mode : name))
}

function resolveOptions(environment, vite) {
  const { conditions, mainFields, extensions, preserveSymlinks, dedupe } = environment?.resolve ?? vite.resolve
  return { conditions: conditionsFor(vite, conditions), mainFields, extensions, preserveSymlinks, dedupe: dedupe ?? [] }
}

// Since 8.4.6, Vite gives a line without a position the one of the line before, and a coverage
// report counts it. Asked for, and not read from the version, which could change it again.
async function fillsLines(vite) {
  // The third line of the result, `return A`, is in no source. A broken tsconfig.json makes
  // this fail, which is no reason to stop a project that never needs that file.
  const compiled = await vite.transformWithOxc?.('enum A { B }', 'a.ts').catch(() => {})
  return !!compiled?.map?.mappings.split(';')[2]
}

// Vite 8 compiles with Oxc and older versions with esbuild. Both can hold the JSX settings.
function jsxOptions({ oxc, esbuild }) {
  const runtimes = { transform: 'classic', automatic: 'automatic' }
  const older = { runtime: runtimes[esbuild?.jsx], importSource: esbuild?.jsxImportSource, pragma: esbuild?.jsxFactory, pragmaFrag: esbuild?.jsxFragment }
  const { runtime, importSource, pragma, pragmaFrag } = oxc ? (oxc.jsx ?? {}) : older
  // Without esbuild, a plugin compiles JSX, and the ones for React use the automatic runtime.
  const default_runtime = !oxc && esbuild ? 'classic' : 'automatic'
  return { runtime: runtime ?? null, default_runtime, import_source: importSource ?? null, pragma: pragma ?? null, pragma_frag: pragmaFrag ?? null }
}

// Set when the config itself is wrong. Other errors can be mistakes of this script.
let refused = false

try {
  const { version } = await installed(root)
  const [major, minor] = version.split('.').map(Number)
  // Older versions give another meaning to some options.
  if (major < 4 || (major === 4 && minor < 1)) {
    write({ unsupported: `Vitest ${version}` })
  } else {
    const opened = await open({ root, options }).catch(error => {
      refused = true
      throw error
    })
    const { root: main, files } = opened
    const projects = []
    let unsupported
    let package_conditions
    for (const project of opened.projects) {
      const { vite: config, config: test } = project
      const compiled = await viteFiles({ vite: config, test, module: opened.module })
      // The packages of all projects are compiled into one script.
      const conditions = [...new Set(conditionsFor(config, config.ssr?.resolve?.conditions))]
      package_conditions ??= conditions
      const differs = String(conditions) !== String(package_conditions)
      projects.push({
        name: project.name || null,
        types: test.typecheck?.enabled ? { include: test.typecheck.include, exclude: test.typecheck.exclude } : null,
        blocker: blockers(test) ?? (differs ? 'ssr.resolve.conditions that other projects do not have' : null),
        plain_class_names: test.css?.modules?.classNameStrategy === 'non-scoped',
        root: test.root,
        dir: resolve(test.dir ?? test.root),
        include: test.include,
        exclude: test.exclude,
        include_source: test.includeSource ?? [],
        environment: test.environment,
        setup_files: [test.setupFiles ?? []].flat(),
        max_workers: test.maxWorkers || null,
        file_parallelism: test.fileParallelism !== false,
        group_order: test.sequence?.groupOrder ?? 0,
        threads: test.pool === 'threads',
        debugger: !!project.forWorker.debugger,
        inline: [test.server?.deps?.inline ?? []].flat(2).filter(value => value !== true).map(pattern),
        inline_all: test.server?.deps?.inline === true,
        external: [test.server?.deps?.external ?? []].flat(2).map(pattern),
        alias: config.resolve.alias.map(({ find, replacement }) => ({ find: pattern(find), replacement: String(replacement) })),
        vite: compiled,
        nested_mocks: opened.major < 5,
        keeps_vite: keepsVite(compiled, config.root, files.filter(existsSync)),
        ssr: resolveOptions(config.environments?.ssr, config),
        client: resolveOptions(config.environments?.client, config),
        jsx: jsxOptions(config),
        css: (test.css?.include?.length ?? 0) > 0 || test.css === true,
        tsconfig_paths: !!config.resolve.tsconfigPaths || config.plugins.some(({ name }) => /^(vite-)?tsconfig-paths/.test(name)),
        public_dir: config.publicDir || null,
        assets_inline_limit: typeof config.build.assetsInlineLimit === 'number' ? config.build.assetsInlineLimit : 4096,
        // Only the root config decides it.
        ignore_unhandled: !!main.config.dangerouslyIgnoreUnhandledErrors,
        // Holds regular expressions and undefined values, so JSON would lose parts of it.
        config: serialize(project.forWorker).toString('base64'),
        provided: serialize({ ...main.config.provide, ...test.provide }).toString('base64'),
        exec_argv: [...conditions.flatMap(name => ['--conditions', name]), ...(test.execArgv ?? [])],
        // Projects get the variables of the root config too.
        env_prefixes: [main.vite, config].flatMap(it => it.envPrefix ?? []),
        env_dirs: [main.vite, config].filter(it => it.envDir).map(it => resolve(it.root, it.envDir)),
      })
    }
    // With `test.projects`, the root config is not one of the projects.
    const top = main.config
    if (typeof top.onUnhandledError === 'function') unsupported ??= 'onUnhandledError'
    // milon calls it without the test, which only Vitest's own process has.
    if (top.onConsoleLog?.length > 2) unsupported ??= 'onConsoleLog with the test as an argument'
    if (top.sequence.sequencer) unsupported ??= 'a sequencer of its own'
    const global_setup = [...new Set([main, ...opened.projects].flatMap(({ config }) => config.globalSetup))]
    const reports = readReports(opened.reporters)
    if (reports.junit) reports.junit = resolve(top.root, reports.junit)
    // milon knows better than Vitest's own pattern which files the config needs.
    const rerun_triggers = (top.forceRerunTriggers ?? []).filter(glob => !glob.includes('{vitest,vite}')).map(glob => glob.replace(/^\//, ''))
    const listed = list(top.projects)
    // A new folder can match a pattern, and only Vitest knows which ones do.
    const globs = listed.some(project => typeof project !== 'object' && /[*?{[(]/.test(String(project)))
    // Without a seed in the config, each start mixes in another order.
    const mixes = top.shufflesFiles || opened.projects.some(({ config }) => config.sequence.shuffle)
    // It mixes in another way, and has a `seed` outside of `sequence`.
    if (mixes && (major > 5 || (major === 5 && minor >= 2))) unsupported ??= 'the random order of Vitest 5.2 and newer'
    const cacheable = !globs && !(mixes && !top.hasSeed)
    const silent = top.silent === 'passed-only' ? 'passed-only' : top.silent ? 'yes' : 'no'
    // What the config changed. Vitest starts its workers with the variables of its own process.
    const env = Object.fromEntries([...new Set([...Object.keys(environment), ...Object.keys(process.env)])].filter(name => process.env[name] !== environment[name]).map(name => [name, process.env[name] ?? null]))
    write({
      version,
      vitest: opened.folder,
      files,
      projects,
      unsupported: unsupported ?? null,
      cacheable,
      env,
      global_setup,
      reports,
      rerun_triggers,
      silent,
      package_conditions: package_conditions ?? [],
      watch_patterns: list(top.watchTriggerPatterns).length > 0,
      coverage: !!top.coverage.enabled,
      coverage_blocker: coverageBlocker(top.coverage, top.experimental),
      fills_lines: await fillsLines(opened.module),
      pass_with_no_tests: !!top.passWithNoTests,
      bail: top.bail ?? 0,
      filters_logs: typeof top.onConsoleLog === 'function',
      seed: mixes ? top.sequence.seed : null,
      shuffles_files: top.shufflesFiles,
    })
  }
} catch (error) {
  // Vitest would fail in the same way, so nothing falls back to it.
  if (refused) write({ invalid: `the config cannot be used: ${clean(error?.message ?? error)}` })
  else if (error instanceof NoVite) write({ invalid: error.message })
  else write({ broken: `a config that could not be loaded here (${error.message})` })
}

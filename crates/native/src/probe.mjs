// Runs once per config change. Vitest and Vite read the project's config, because it is
// JavaScript, and this prints the parts the native engine needs. The answer is cached.
import { existsSync, readFileSync, realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'
import { serialize } from 'node:v8'

process.execArgv = []
process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

const root = process.cwd()
const options = JSON.parse(process.argv[1])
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
async function viteFiles({ vite, test }) {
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
  if (compilerSetting(vite) || (await customCompiler({ config: vite }))) return ''
  return own.length > 0 ? [...new Set(own)].join('|') : null
}

function blockers(test) {
  if (test.browser?.enabled) return 'browser mode'
  if (test.typecheck?.enabled) return 'type tests'
  if (test.benchmark?.enabled) return 'benchmarks'
  if (typeof test.onUnhandledError === 'function') return 'onUnhandledError'
  if (test.isolate === false) return 'isolate: false'
  if (!['forks', 'threads', undefined].includes(test.pool)) return `the pool "${test.pool}"`
  if (typeof test.resolveSnapshotPath === 'function') return 'resolveSnapshotPath'
  if (test.server?.deps?.external?.length > 0) return 'server.deps.external'
  if (test.deps?.interopDefault === false) return 'deps.interopDefault: false'
  if (test.experimental?.viteModuleRunner === false) return 'viteModuleRunner: false'
}

function coverageBlocker({ provider, autoAttachSubprocess }) {
  // Istanbul puts its counters in the code while Vite compiles it.
  if (provider !== 'v8') return `coverage with ${provider}`
  if (autoAttachSubprocess) return 'coverage.autoAttachSubprocess'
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
async function customCompiler({ config }) {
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
    const fromVitest = createRequire(createRequire(`${root}/x.js`).resolve('vitest/package.json'))
    const { loadConfigFromFile } = await import(pathToFileURL(fromVitest.resolve('vite')).href)
    const loaded = config.configFile ? await loadConfigFromFile({ command: 'serve', mode: 'test' }, config.configFile, root, 'silent') : null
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

function resolveOptions(environment, vite) {
  const { conditions, mainFields, extensions, preserveSymlinks, dedupe } = environment?.config?.resolve ?? vite.resolve
  return { conditions, mainFields, extensions, preserveSymlinks, dedupe: dedupe ?? [] }
}

// Since 8.4.6, Vite gives a line without a position the one of the line before, and a coverage
// report counts it. Asked for, and not read from the version, which could change it again.
async function fillsLines(vitestRoot) {
  const vite = await import(pathToFileURL(createRequire(`${vitestRoot}/x.js`).resolve('vite')).href)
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

// Set when Vitest itself refuses the config. Other errors can be mistakes of this script.
let refused = false

try {
  const { BaseSequencer, createVitest, version } = await import('vitest/node')
  const [major, minor] = version.split('.').map(Number)
  // The worker of 4.0 keeps mocks and state between files in another way.
  if (major < 4 || (major === 4 && minor < 1)) {
    write({ unsupported: `Vitest ${version}` })
  } else {
    const vitest = await createVitest('test', { root, watch: false, ...options }, { plugins: [replaceReporters({})] }).catch(error => {
      refused = true
      throw error
    })
    const projects = []
    let unsupported
    // Before Vitest 5, projects inside the root config do not name its file.
    const files = new Set([vitest.vite, ...vitest.projects.map(({ vite }) => vite)].flatMap(({ config }) => [config.configFile, ...config.configFileDependencies]).filter(Boolean))
    for (const project of vitest.projects) {
      const { vite, config: test } = project
      const { config } = vite
      const compiled = await viteFiles({ vite: config, test })
      projects.push({
        name: project.name || null,
        blocker: blockers(test) ?? null,
        plain_class_names: test.css?.modules?.classNameStrategy === 'non-scoped',
        root: test.root,
        dir: test.dir ?? test.root,
        include: test.include,
        exclude: test.exclude,
        include_source: test.includeSource ?? [],
        environment: test.environment,
        setup_files: [test.setupFiles ?? []].flat(),
        // Before Vitest 5, projects do not inherit it.
        max_workers: Number(test.maxWorkers ?? vitest.config.maxWorkers) || null,
        file_parallelism: test.fileParallelism !== false,
        group_order: test.sequence?.groupOrder ?? 0,
        threads: test.pool === 'threads',
        inline: [test.server?.deps?.inline ?? []].flat(2).filter(value => value !== true).map(pattern),
        inline_all: test.server?.deps?.inline === true,
        alias: config.resolve.alias.map(({ find, replacement }) => ({ find: pattern(find), replacement: String(replacement) })),
        vite: compiled,
        keeps_vite: keepsVite(compiled, config.root, [...files].filter(existsSync)),
        ssr: resolveOptions(vite.environments?.ssr, config),
        client: resolveOptions(vite.environments?.client, config),
        jsx: jsxOptions(config),
        css: (test.css?.include?.length ?? 0) > 0 || test.css === true,
        tsconfig_paths: !!config.resolve.tsconfigPaths || config.plugins.some(({ name }) => /^(vite-)?tsconfig-paths/.test(name)),
        assets_inline_limit: typeof config.build.assetsInlineLimit === 'number' ? config.build.assetsInlineLimit : 4096,
        ignore_unhandled: !!test.dangerouslyIgnoreUnhandledErrors,
        // Holds regular expressions and undefined values, so JSON would lose parts of it.
        config: serialize(project.serializedConfig).toString('base64'),
        provided: serialize(project.getProvidedContext()).toString('base64'),
        exec_argv: test.execArgv ?? [],
      })
    }
    // With `test.projects`, the root config is not one of the projects.
    if (typeof vitest.config.onUnhandledError === 'function') unsupported ??= 'onUnhandledError'
    // milon calls it without the test, which only Vitest's own process has.
    if (vitest.config.onConsoleLog?.length > 2) unsupported ??= 'onConsoleLog with the test as an argument'
    const { sequencer, seed } = vitest.config.sequence
    // Vitest does not export the second one.
    const shuffles = sequencer.name === 'RandomSequencer' && Object.getPrototypeOf(sequencer) === BaseSequencer
    if (sequencer !== BaseSequencer && !shuffles) unsupported ??= 'a sequencer of its own'
    const global_setup = [...new Set([vitest, ...vitest.projects].flatMap(({ config }) => config.globalSetup ?? []).flat())]
    const pass_with_no_tests = !!vitest.config.passWithNoTests
    const vitestRoot = realpathSync(dirname(createRequire(`${root}/x.js`).resolve('vitest/package.json')))
    if (reports.junit) reports.junit = resolve(vitest.config.root, reports.junit)
    // Vitest's own ones are the config and every `package.json`, which milon treats by itself.
    const rerun_triggers = (vitest.config.forceRerunTriggers ?? []).filter(glob => !/package\.json|\{vitest,vite\}/.test(glob)).map(glob => glob.replace(/^\//, ''))
    const listed = vitest.vite.config.test?.projects ?? []
    // A new folder can match a pattern, and only Vitest knows which ones do.
    const globs = listed.some(project => typeof project !== 'object' && /[*?{[(]/.test(String(project)))
    // Without a seed in the config, each start mixes in another order.
    const mixes = shuffles || vitest.projects.some(({ config }) => config.sequence.shuffle)
    const cacheable = !globs && !(mixes && vitest.vite.config.test?.sequence?.seed === undefined)
    const silent = vitest.config.silent === 'passed-only' ? 'passed-only' : vitest.config.silent ? 'yes' : 'no'
    write({ version, cacheable, coverage: !!vitest.config.coverage?.enabled, coverage_blocker: coverageBlocker(vitest.config.coverage), fills_lines: await fillsLines(vitestRoot), reports, vitest: vitestRoot, files: [...files], global_setup, pass_with_no_tests, rerun_triggers, bail: vitest.config.bail ?? 0, silent, filters_logs: typeof vitest.config.onConsoleLog === 'function', seed: mixes ? seed : null, shuffles_files: shuffles, projects, unsupported: unsupported ?? null })
  }
} catch (error) {
  if (refused) write({ invalid: stripVTControlCharacters(String(error?.message ?? error)) })
  else write({ broken: `a config that Vitest could not load here (${error.message})` })
}

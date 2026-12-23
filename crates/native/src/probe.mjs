// Runs once per config change. Vitest and Vite read the project's config, because it is
// JavaScript, and this prints the parts the native engine needs. The answer is cached.
import { realpathSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname } from 'node:path'
import { serialize } from 'node:v8'

process.execArgv = []
process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

const root = process.cwd()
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
const COMPILERS = /^vite:(vue|svelte|solid|preact|legacy|mdx|marko)/

const HOOKS = ['resolveId', 'load', 'transform']

function blockers({ config }) {
  const { vite, test } = config
  const plugin = vite.plugins.find(
    ({ name, ...hooks }) =>
      HOOKS.some(hook => hooks[hook]) && (COMPILERS.test(name) || !COVERED.some(pattern => pattern.test(name))),
  )
  if (plugin) return `the Vite plugin "${plugin.name}"`
  if (test.bail > 0) return 'bail'
  if (test.browser?.enabled) return 'browser mode'
  if (test.typecheck?.enabled) return 'type tests'
  if (test.coverage?.enabled) return 'coverage'
  if (test.benchmark?.enabled) return 'benchmarks'
  if (typeof test.onUnhandledError === 'function') return 'onUnhandledError'
  if (test.isolate === false) return 'isolate: false'
  if (!['forks', 'threads', undefined].includes(test.pool)) return `the pool "${test.pool}"`
  if (typeof test.resolveSnapshotPath === 'function') return 'resolveSnapshotPath'
  const define = Object.entries(vite.define ?? {}).find(([key, value]) => key !== value)
  if (define) return `the define "${define[0]}"`
  if (test.includeSource?.length > 0) return 'tests inside source files'
  if (test.experimental?.viteModuleRunner === false) return 'viteModuleRunner: false'
}

const pattern = value =>
  value instanceof RegExp ? { source: value.source, flags: value.flags } : { text: String(value) }

function resolveOptions(environment, vite) {
  const { conditions, mainFields, extensions, preserveSymlinks, dedupe } = environment?.config?.resolve ?? vite.resolve
  return { conditions, mainFields, extensions, preserveSymlinks, dedupe: dedupe ?? [] }
}

// Vite 8 compiles with Oxc and older versions with esbuild. Both can hold the JSX settings.
function jsxOptions({ oxc, esbuild }) {
  if (typeof oxc?.jsx === 'object') return { runtime: oxc.jsx.runtime ?? null, import_source: oxc.jsx.importSource ?? null }
  return { runtime: esbuild?.jsx === 'automatic' ? 'automatic' : null, import_source: esbuild?.jsxImportSource ?? null }
}

try {
  const { createVitest, version } = await import('vitest/node')
  const major = Number.parseInt(version)
  if (major < 4) {
    write({ unsupported: `Vitest ${version}` })
  } else {
    const vitest = await createVitest('test', { root, watch: false, reporters: [{}] }, {})
    const projects = []
    let unsupported
    const files = new Set()
    for (const project of vitest.projects) {
      const { vite, config: test } = project
      const { config } = vite
      unsupported ??= blockers({ config: { vite: config, test } })
      for (const file of [config.configFile, ...config.configFileDependencies]) if (file) files.add(file)
      for (const alias of config.resolve.alias) if (alias.customResolver) unsupported ??= 'an alias with customResolver'
      projects.push({
        name: project.name || null,
        root: test.root,
        dir: test.dir ?? test.root,
        include: test.include,
        exclude: test.exclude,
        environment: test.environment,
        setup_files: [test.setupFiles ?? []].flat(),
        max_workers: Number(test.maxWorkers) || null,
        file_parallelism: test.fileParallelism !== false,
        inline: [test.server?.deps?.inline ?? []].flat(2).filter(value => value !== true).map(pattern),
        inline_all: test.server?.deps?.inline === true,
        alias: config.resolve.alias.map(({ find, replacement }) => ({ find: pattern(find), replacement: String(replacement) })),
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
    if (vitest.config.bail > 0) unsupported ??= 'bail'
    if (vitest.config.coverage?.enabled) unsupported ??= 'coverage'
    if (typeof vitest.config.onUnhandledError === 'function') unsupported ??= 'onUnhandledError'
    const global_setup = [...new Set([vitest, ...vitest.projects].flatMap(({ config }) => config.globalSetup ?? []).flat())]
    const pass_with_no_tests = !!vitest.config.passWithNoTests
    const vitestRoot = realpathSync(dirname(createRequire(`${root}/x.js`).resolve('vitest/package.json')))
    const listed = vitest.vite.config.test?.projects ?? []
    // A new folder can match a pattern, and only Vitest knows which ones do.
    const cacheable = !listed.some(project => typeof project !== 'object' && /[*?{[(]/.test(String(project)))
    write({ version, cacheable, vitest: vitestRoot, node: process.version, files: [...files], global_setup, pass_with_no_tests, projects, unsupported: unsupported ?? null })
  }
} catch (error) {
  write({ unsupported: `a config that Vitest could not load here (${error.message})` })
}

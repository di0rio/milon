// Compiles the files that Rust cannot, with the Vite and the plugins of the project: `.vue` and
// `.svelte`, `?worker`, or every file when a plugin can change any of them. It starts only when
// such a file is not in the cache. `reports.mjs` goes in front of it.
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

process.execArgv = []
process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

const { vitest: folder, options } = JSON.parse(process.argv[2])
// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)
const clean = value => stripVTControlCharacters(String(value ?? ''))

const started = start()
started.catch(() => {})

async function start() {
  const { createVitest } = await import(pathToFileURL(`${folder}/dist/node.js`).href)
  return createVitest('test', { root: process.cwd(), watch: false, ...options }, { plugins: [replaceReporters({})] })
}

/** The addresses that Vite gave to files, because some plugins know only those. */
const addresses = new Map()

async function compile(environment, id) {
  const { moduleGraph, pluginContainer, config } = environment
  const key = `${environment.name} ${id}`
  const file = id.split('?')[0]
  const address = addresses.get(key) ?? (id.startsWith(`${config.root}/`) ? id.slice(config.root.length) : /^(?:\/|[A-Za-z]:\/)/.test(id) ? `/@fs/${id.replace(/^\//, '')}` : id)
  try {
    const result = await environment.transformRequest(address)
    if (!result) throw new Error(`Vite has no code for ${id}`)
    const resolved = {}
    for (const url of [...(result.deps ?? []), ...(result.dynamicDeps ?? [])]) {
      // The code wraps names that are no paths, and the graph does not.
      const plain = url.replace(/^\/@id\//, '').replace('__x00__', '\0')
      const module = await moduleGraph.getModuleByUrl(plain)
      if (!module?.id) continue
      resolved[url] = module.id
      addresses.set(`${environment.name} ${module.id}`, plain)
    }
    // Vitest resolves these while the test runs, as they are written.
    for (const [, path] of result.code.matchAll(/\b(?:mock|unmock|doMock|doUnmock|importActual|importMock)\(\s*["']([^"']+)["']/g)) {
      const found = await pluginContainer.resolveId(path, file)
      if (found) resolved[path] = found.id
    }
    return { id, code: result.code, map: result.map?.mappings ? JSON.stringify(result.map) : '', resolved }
  } catch (error) {
    const { line, column } = error?.loc ?? {}
    return { id, code: '', map: '', resolved: {}, error: clean(error?.message ?? error), error_name: clean(error?.name ?? 'Error'), error_at: line ? [line, (column ?? 0) + 1] : null }
  }
}

async function answer({ project: name, environment: kind, ids, resolve }) {
  const vitest = await started
  const environment = vitest.projects.find(project => (project.name || '') === name).vite.environments[kind]
  if (resolve) return send({ resolved: (await environment.pluginContainer.resolveId(...resolve))?.id ?? null })
  send({ modules: await Promise.all(ids.map(id => compile(environment, id))) })
}

let last = Promise.resolve()
createInterface({ input: process.stdin })
  .on('line', line => {
    last = last.then(() => answer(JSON.parse(line))).catch(error => send({ broken: clean(error?.message ?? error) }))
  })
  // milon is gone. Do not outlive it.
  .on('close', () => process.exit(0))

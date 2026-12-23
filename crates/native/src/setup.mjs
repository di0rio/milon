// Runs `globalSetup` in a process of its own, with Vitest's own code. It stays until milon
// closes its input, and then runs the teardown.
import { stripVTControlCharacters } from 'node:util'
import { serialize } from 'node:v8'

process.execArgv = []
process.env.TEST = 'true'
process.env.VITEST = 'true'
process.env.NODE_ENV ??= 'test'

const { root, watch, projects, options } = JSON.parse(process.argv[1])
// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)
// Exit from the callback: on Windows, pipes are asynchronous and would lose the last lines.
const exit = code => process.stdout.write('', () => process.exit(code))
// Listening before the setup runs, because milon can ask for the end during it.
const asked = new Promise(done => process.stdin.on('end', done).on('error', done).resume())

let vitest
try {
  const { createVitest } = await import('vitest/node')
  vitest = await createVitest('test', { root, watch, reporters: [{}], ...options }, {})
  const before = { ...process.env }
  // Vitest adds the root project by itself.
  const wanted = vitest.projects.filter(project => !projects || projects.includes(project.name))
  await vitest.initializeGlobalSetup(wanted.map(project => ({ project })))
  // Only Vitest can call these when a file changes.
  if (watch && vitest._onUserTestsRerun.length > 0) {
    await vitest.close()
    send({ type: 'setup_watches' })
    exit(0)
  } else {
    const env = {}
    for (const key of Object.keys({ ...before, ...process.env })) {
      if (before[key] !== process.env[key]) env[key] = process.env[key] ?? null
    }
    const provided = Object.fromEntries(
      vitest.projects.map(project => [project.name, serialize(project.getProvidedContext()).toString('base64')]),
    )
    send({ type: 'setup', env, provided })
    // Without `await`: when a teardown never settles and nothing else runs, Node ends with 13
    // for the module that waits. For Vitest it is fine.
    asked
      .then(() => vitest.close())
      // Vitest reports a failed teardown only through the exit code.
      .then(() => exit(process.exitCode ?? 0))
      .catch(fail)
  }
} catch (error) {
  await fail(error)
}

async function fail(error) {
  await vitest?.close().catch(() => {})
  const clean = value => stripVTControlCharacters(String(value))
  send({ type: 'setup_failed', name: clean(error?.name ?? 'Error'), message: clean(error?.message ?? error) })
  exit(1)
}

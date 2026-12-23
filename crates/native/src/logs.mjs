// Asks the `onConsoleLog` of the config which logs to show. It is JavaScript, so it needs a
// process with the config, which starts at the first log. `reports.mjs` goes in front of it.
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { stripVTControlCharacters } from 'node:util'

process.execArgv = []

// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)

let decide
createInterface({ input: process.stdin })
  .on('line', line => {
    const { type, vitest, options, text, stream } = JSON.parse(line)
    if (type === 'prepare') decide = load(vitest, options)
    // Each answer waits for the one before, because milon matches them by their order.
    else decide = decide.then(show => (send({ type: 'shown', ...answer(show, text, stream) }), show))
  })
  // milon is gone. Do not outlive it.
  .on('close', () => process.exit(0))

async function load(folder, options) {
  const { createVitest } = await import(pathToFileURL(`${folder}/dist/node.js`).href)
  const vitest = await createVitest('test', { root: process.cwd(), watch: false, ...options }, { plugins: [replaceReporters({})] })
  return vitest.config.onConsoleLog
}

function answer(show, text, stream) {
  try {
    return { shown: show?.(text, stream) !== false }
  } catch (error) {
    const clean = value => stripVTControlCharacters(String(value))
    // It fails the run, as in Vitest.
    return { shown: false, error: { name: clean(error?.name ?? 'Error'), message: clean(error?.message ?? error), diff: null, stack: [] } }
  }
}

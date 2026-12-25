// Asks the `onConsoleLog` of the config which logs to show. It is JavaScript, so it needs a
// process with the config, which starts at the first log.
import { createInterface } from 'node:readline'
import { clean, open } from './config.mjs'

process.execArgv = []

// The leading newline ends any partial line that other code left on stdout.
const send = message => process.stdout.write(`\n\x1e${JSON.stringify(message)}\n`)

let decide
createInterface({ input: process.stdin })
  .on('line', line => {
    const { type, options, text, stream } = JSON.parse(line)
    if (type === 'prepare') decide = open({ root: process.cwd(), options }).then(({ root }) => root.config.onConsoleLog)
    // Each answer waits for the one before, because milon matches them by their order.
    else decide = decide.then(show => (send({ type: 'shown', ...answer(show, text, stream) }), show))
  })
  // milon is gone. Do not outlive it.
  .on('close', () => process.exit(0))

function answer(show, text, stream) {
  try {
    return { shown: show?.(text, stream) !== false }
  } catch (error) {
    // It fails the run, as in Vitest.
    return { shown: false, error: { name: clean(error?.name ?? 'Error'), message: clean(error?.message ?? error), diff: null, stack: [] } }
  }
}

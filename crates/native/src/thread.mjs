// Runs `worker.mjs` in a thread, for `pool: 'threads'`: there `isMainThread` is false and
// `process.chdir` fails. It is alone in its process, so milon can still kill a stuck test.
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { Worker } from 'node:worker_threads'

// The thread has all flags of this process already. These are named again, because `fork` in a
// test gives the child what `process.execArgv` says.
const execArgv = process.execArgv.flatMap((flag, at, all) => (/^(?:--conditions|-C)$/.test(flag) ? [flag, all[at + 1]] : /^--conditions=/.test(flag) ? [flag] : []))
const thread = new Worker(pathToFileURL(process.argv[1]), { execArgv })
createInterface({ input: process.stdin })
  .on('line', line => thread.postMessage(line))
  // milon is gone. Do not outlive it.
  .on('close', () => process.exit(1))
thread.on('error', error => console.error(error))
thread.on('exit', code => {
  process.exitCode = code
  process.stdin.destroy()
})

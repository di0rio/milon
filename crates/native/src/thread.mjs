// Runs `worker.mjs` in a thread, for `pool: 'threads'`: there `isMainThread` is false and
// `process.chdir` fails. It is alone in its process, so milon can still kill a stuck test.
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'
import { Worker } from 'node:worker_threads'

const thread = new Worker(pathToFileURL(process.argv[1]), { execArgv: [] })
createInterface({ input: process.stdin })
  .on('line', line => thread.postMessage(line))
  // milon is gone. Do not outlive it.
  .on('close', () => process.exit(1))
thread.on('error', error => console.error(error))
thread.on('exit', code => {
  process.exitCode = code
  process.stdin.destroy()
})

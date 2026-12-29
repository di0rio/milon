import http from 'node:http'
import { Worker } from 'node:worker_threads'
import { it } from 'vitest'

// What stays open cannot be closed from outside, so milon takes another process.
it('port is free', async () => {
  const server = http.createServer(() => {})
  await new Promise<void>((ok, no) => server.on('error', no).listen(45871, ok))
  new Worker('setInterval(()=>{},1000)', { eval: true })
})

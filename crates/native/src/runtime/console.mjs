// A console that says which test wrote each text.
import { Console } from 'node:console'
import { Writable } from 'node:stream'

/** `write(stream, text, owner)` gets all that one owner wrote without a pause, as one text. */
export function createConsole(ownerNow, write) {
  const waiting = new Map()
  const flush = owner => {
    const { first, texts } = waiting.get(owner)
    waiting.delete(owner)
    for (const name of first === 'stdout' ? ['stdout', 'stderr'] : ['stderr', 'stdout']) {
      if (texts[name]) write(name, texts[name], owner)
    }
  }
  const stream = name =>
    new Writable({
      write(data, _encoding, done) {
        const owner = ownerNow()
        if (!waiting.has(owner)) {
          waiting.set(owner, { first: name, texts: {} })
          queueMicrotask(() => flush(owner))
        }
        const { texts } = waiting.get(owner)
        texts[name] = (texts[name] ?? '') + data
        done()
      },
    })
  return new Console({ stdout: stream('stdout'), stderr: stream('stderr'), colorMode: false, groupIndentation: 2 })
}

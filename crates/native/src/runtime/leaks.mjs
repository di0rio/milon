// Finds what a test file starts and never ends, for `detectAsyncLeaks`.
import { createHook } from 'node:async_hooks'

const { setImmediate } = globalThis

/** Node starts these for itself. */
const IGNORED = new Set(['DNSCHANNEL', 'ELDHISTOGRAM', 'PerformanceObserver', 'RANDOMBYTESREQUEST', 'SIGNREQUEST', 'STREAM_END_OF_STREAM', 'TCPWRAP', 'TIMERWRAP', 'TLSWRAP', 'ZLIB'])

/** Watches from now on. Call the result for what is still open. */
export function watchLeaks(testFile) {
  const open = new Map()
  const hook = createHook({
    init(id, type, trigger, resource) {
      if (IGNORED.has(type)) return
      const { stackTraceLimit } = Error
      Error.stackTraceLimit = 100
      let { stack } = new Error('leak')
      Error.stackTraceLimit = stackTraceLimit
      // Node loads some of its own parts when a test first uses them.
      if (stack.includes('node:internal/bootstrap/realm')) return
      if (!stack.includes(testFile)) {
        // The file can have started what started this.
        stack = open.get(trigger)?.stack
        if (!stack) return
      }
      open.set(id, { type, stack, resource: new WeakRef(resource) })
    },
    destroy(id) {
      if (open.get(id)?.type !== 'PROMISE') open.delete(id)
    },
    promiseResolve: id => open.delete(id),
  }).enable()
  return async () => {
    await new Promise(done => setImmediate(done))
    hook.disable()
    const own = [process.stdin, process.stdout, process.stderr].map(stream => stream._handle)
    return [...open.values()].filter(({ type, resource }) => {
      const it = resource.deref()
      if (['PIPEWRAP', 'TTYWRAP'].includes(type) && own.includes(it)) return false
      // A timer with `unref` does not keep the process busy.
      return type === 'PROMISE' || (it ? (it.hasRef?.() ?? true) : false)
    })
  }
}

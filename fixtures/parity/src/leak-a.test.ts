import { next } from 'counter-package'
import { expect, it, vi } from 'vitest'

// The same file twice. Whichever runs second fails if anything stays behind.
it('starts clean', () => {
  expect(next()).toBe(1)
  expect(globalThis.leaked).toBeUndefined()
  expect(process.env.LEAKED).toBeUndefined()
  expect(process.env.FROM_CONFIG).toBe('yes')
  expect(globalThis.setupRuns).toBe(1)
  expect(process.listenerCount('milon-leak')).toBe(0)
  expect(vi.isFakeTimers()).toBe(false)
  expect(Math.abs(Date.now() - performance.timeOrigin - performance.now())).toBeLessThan(5000)
  expect(typeof fetch).toBe('function')
})
it('leaves a mess', () => {
  globalThis.leaked = true
  process.env.LEAKED = 'yes'
  process.on('milon-leak', () => {})
  setInterval(() => {}, 1)
  globalThis.fetch = undefined
  vi.stubGlobal('performance', undefined)
  vi.useFakeTimers({ now: 0 })
})

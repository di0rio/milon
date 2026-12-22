import { beforeEach, expect, it, vi } from 'vitest'

beforeEach(() => vi.resetModules())
it('doMock applies to later imports', async () => {
  vi.doMock('./math', () => ({ add: () => 7, default: class {} }))
  expect((await import('./uses-math')).sum(1)).toBe(7)
  vi.doUnmock('./math')
})
it('resetModules gives a new copy', async () => {
  const first = await import('./math')
  vi.resetModules()
  expect(await import('./math')).not.toBe(first)
  expect((await import('./uses-math')).sum(1, 2)).toBe(3)
})

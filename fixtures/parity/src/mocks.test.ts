import { readFileSync } from 'node:fs'
import { next } from 'counter-package'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { add } from './math'
import { calculate, read, sum } from './uses-math'

const { fake } = vi.hoisted(() => ({ fake: vi.fn(() => 42) }))
vi.mock('./math', async importOriginal => ({ ...(await importOriginal<typeof import('./math')>()), add: fake }))
vi.mock('node:fs', () => ({ readFileSync: vi.fn(() => 'mocked file') }))
vi.mock(import('counter-package'), () => ({ next: () => 'mocked package' }))

afterEach(() => vi.clearAllMocks())

describe('vi.mock', () => {
  it('replaces one export', () => {
    expect(sum(1, 2)).toBe(42)
    expect(add).toHaveBeenCalledTimes(2)
  })
  it('keeps the others', () => expect(calculate()).toBe(2))
  it('replaces built-in modules', () => {
    expect(read()).toBe('mocked file')
    expect(readFileSync).toHaveBeenCalledWith('/nothing', 'utf8')
  })
  it('replaces packages', () => expect(next()).toBe('mocked package'))
  it('reaches the original', async () => {
    const real = await vi.importActual<typeof import('./math')>('./math')
    expect(real.add(1, 2)).toBe(3)
  })
})

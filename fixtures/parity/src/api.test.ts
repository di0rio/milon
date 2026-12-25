import { afterAll, beforeAll, describe, expect, expectTypeOf, it, onTestFinished, test, vi } from 'vitest'

const order: string[] = []
describe('hooks', () => {
  beforeAll(() => {
    order.push('before')
    return () => void order.push('cleanup')
  })
  afterAll(() => void order.push('after'))
  it('ran the setup hooks', () => expect(globalThis.fromSetup).toBe(true))
  it('finishes', () => {
    onTestFinished(() => void order.push('finished'))
    expect(order).toEqual(['before'])
  })
})
it('ran every hook', () => expect(order).toEqual(['before', 'finished', 'after', 'cleanup']))

const withUser = test.extend<{ user: { name: string } }>({
  user: async ({}, use) => {
    await use({ name: 'ana' })
  },
})
withUser('gives fixtures', ({ user }) => expect(user.name).toBe('ana'))
it.each([[1, 2, 3], [2, 2, 4]])('%i + %i = %i', (a, b, c) => expect(a + b).toBe(c))
it.each([{ value: null, text: 'a' }, { value: undefined, text: '' }, { value: [1, { b: 'c' }], text: 'x'.repeat(50) }])('$value and $text and $1', () => {})
it.for([{ n: 2 }])('each $n', ({ n }) => expect(n).toBeEven())
describe.concurrent('together', () => {
  for (const n of [1, 2]) it(`waits ${n}`, async ({ expect }) => {
    await new Promise(done => setTimeout(done, 30))
    expect(n).toBeGreaterThan(0)
  })
})
it.skip('skipped', () => {})
it.todo('later')
it.fails('expected to fail', () => expect(1).toBe(2))
it('skips itself', ({ skip }) => skip('not today'))
let tries = 0
it('passes on retry', { retry: 2 }, () => expect(++tries).toBe(2))
it('moves the clock', () => {
  vi.useFakeTimers()
  const done = vi.fn()
  setTimeout(done, 60_000)
  vi.advanceTimersByTime(60_000)
  expect(done).toHaveBeenCalled()
  vi.useRealTimers()
})
it('polls', async () => {
  let n = 0
  await expect.poll(() => ++n, { interval: 5 }).toBe(3)
})
it('types', () => expectTypeOf(1).toBeNumber())

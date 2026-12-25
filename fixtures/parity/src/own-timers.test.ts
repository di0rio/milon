// Fake timers and the fake date.
import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'

afterEach(() => vi.useRealTimers())

// What ran, and at which fake millisecond.
function recorder() {
  const start = Date.now()
  const log: string[] = []
  return { log, at: (name: string) => () => log.push(`${name} ${Date.now() - start}`) }
}

describe('fake timers', () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  test('runs timers in the order of their time', () => {
    const { log, at } = recorder()
    setTimeout(at('late'), 20)
    setTimeout(at('first'), 10)
    setTimeout(at('second'), 10)
    setImmediate(at('immediate'))
    setTimeout(at('text'), '5' as any)
    setTimeout(at('negative'), -1)
    clearTimeout(setTimeout(at('cancelled'), 1))
    setTimeout(() => setTimeout(at('nested'), 0), 10)
    expect(vi.getTimerCount()).toBe(7)
    vi.advanceTimersByTime(20)
    expect(log).toEqual(['immediate 0', 'negative 0', 'text 5', 'first 10', 'second 10', 'nested 11', 'late 20'])
  })

  test('repeats intervals until they are cleared', () => {
    const { log, at } = recorder()
    const id = setInterval(at('tick'), 10)
    vi.advanceTimersByTime(25)
    vi.advanceTimersToNextTimer()
    clearInterval(id)
    vi.runAllTimers()
    expect(log).toEqual(['tick 10', 'tick 20', 'tick 30'])
  })

  test('runs only the pending timers', () => {
    const { log, at } = recorder()
    setTimeout(() => setTimeout(at('added'), 100), 10)
    setTimeout(at('pending'), 50)
    vi.runOnlyPendingTimers()
    expect(log).toEqual(['pending 50'])
    expect(vi.getTimerCount()).toBe(1)
    vi.clearAllTimers()
    expect(vi.getTimerCount()).toBe(0)
  })

  test('lets promises settle in the async forms', async () => {
    const { log, at } = recorder()
    setTimeout(() => Promise.resolve().then(at('promise')), 10)
    setTimeout(at('timer'), 20)
    await vi.advanceTimersByTimeAsync(15)
    await vi.advanceTimersToNextTimerAsync()
    setTimeout(async () => {
      await null
      setTimeout(at('chained'), 5)
    }, 1)
    await vi.runAllTimersAsync()
    await vi.runOnlyPendingTimersAsync()
    expect(log).toEqual(['promise 10', 'timer 20', 'chained 26'])
  })

  test('behaves like the timers of Node.js', () => {
    const { log, at } = recorder()
    const timer = setTimeout(at('refreshed'), 10)
    expect([timer.hasRef(), timer.unref().hasRef(), timer.ref().hasRef(), typeof Number(timer)]).toEqual([true, false, true, 'number'])
    vi.advanceTimersByTime(6)
    timer.refresh()
    vi.advanceTimersByTime(10)
    expect(log).toEqual(['refreshed 16'])
    expect(() => clearImmediate(setTimeout(at('wrong'), 1) as any)).toThrow('timer created with setTimeout() but cleared with clearImmediate()')
  })

  test('goes on after a timer that throws', () => {
    const { log, at } = recorder()
    setTimeout(() => {
      throw new Error('inside')
    }, 1)
    setTimeout(at('after'), 2)
    expect(() => vi.advanceTimersByTime(5)).toThrow('inside')
    expect(log).toEqual(['after 2'])
  })

  test('runs ticks and frames', () => {
    vi.useFakeTimers({ toFake: ['queueMicrotask'] })
    const ran = vi.fn()
    queueMicrotask(ran)
    vi.runAllTicks()
    expect(ran).toHaveBeenCalledOnce()
    vi.useFakeTimers({ now: 0 })
    vi.advanceTimersByTime(5)
    vi.advanceTimersToNextFrame()
    expect([Date.now(), performance.now()]).toEqual([16, 16])
  })

  test('stops an endless loop', () => {
    vi.useFakeTimers({ loopLimit: 10 })
    setInterval(() => {}, 1)
    expect(() => vi.runAllTimers()).toThrow('Aborting after running 10 timers, assuming an infinite loop!')
    expect(() => vi.advanceTimersByTime(-1)).toThrow('Negative ticks are not supported')
  })

  test('fakes the promise form of setTimeout', async () => {
    const { promisify } = process.getBuiltinModule('node:util')
    const value = promisify(setTimeout)(1000, 'done')
    await vi.advanceTimersByTimeAsync(1000)
    await expect(value).resolves.toBe('done')
  })
})

describe('time', () => {
  test('sets the date without fake timers', () => {
    const real = setTimeout
    vi.setSystemTime(new Date('2001-02-03T04:05:06Z'))
    expect(new Date().toISOString()).toBe('2001-02-03T04:05:06.000Z')
    expect(new Date()).toBeInstanceOf(Date)
    // Vitest 4 has a class here, which needs `new`.
    if ('when' in vi) expect(typeof Date()).toBe('string')
    expect([vi.isFakeTimers(), setTimeout === real]).toEqual([false, true])
    expect(vi.getMockedSystemTime()?.getUTCFullYear()).toBe(2001)
    expect(vi.getRealSystemTime()).toBeGreaterThan(Date.now())
    vi.useRealTimers()
    expect(vi.getMockedSystemTime()).toBeNull()
  })

  test('keeps the waiting time when the date moves', () => {
    vi.useFakeTimers({ now: 1000, toFake: ['Date', 'setTimeout'] })
    class Day extends Date {}
    const ran = vi.fn()
    setTimeout(ran, 100)
    vi.advanceTimersByTime(40)
    vi.setSystemTime(50_000)
    vi.advanceTimersByTime(60)
    expect(ran).toHaveBeenCalledOnce()
    expect([Date.now(), new Day().getTime()]).toEqual([50_060, 50_060])
  })

  test('says that timers are not fake', () => {
    expect(() => vi.advanceTimersByTime(1)).toThrow('Call `vi.useFakeTimers()` in the test file first.')
    expect(() => vi.getTimerCount()).toThrow('timers APIs are not mocked')
  })
})

describe('failures', () => {
  test('a timer that did not run yet', () => {
    vi.useFakeTimers()
    const ran = vi.fn()
    setTimeout(ran, 100)
    vi.advanceTimersByTime(99)
    expect(ran).toHaveBeenCalled()
  })
})

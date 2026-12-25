// Every matcher of `expect`. Many tests fail on purpose: both engines must say the same.
import { assert, chai, describe, expect, should, test, vi } from 'vitest'

class Point {
  constructor(public x = 1) {}
}

const spy = (...calls: any[][]) => {
  const mock = vi.fn((...args: any[]) => args[0]).mockName('spy')
  for (const args of calls) mock(...args)
  return mock
}
const resolved = async () => {
  const mock = vi.fn(async (value: number) => value)
  await mock(1)
  await mock(2)
  return mock
}
const boom = () => {
  throw new TypeError('boom')
}

expect.extend({
  toBeEven(received: number) {
    const { isNot, utils } = this
    return {
      pass: received % 2 === 0,
      actual: received,
      expected: 'even',
      message: () => `${received} is ${isNot ? '' : 'not '}even, ${utils.stringify([received])}`,
    }
  },
  async toBeLater(received: number) {
    return { pass: received === 1, message: () => `later ${received}` }
  },
})

describe('equality', () => {
  test('passes', () => {
    expect(1).toBe(1)
    expect({ a: [1, new Set([2])] }).toEqual({ a: [1, new Set([2])] })
    expect({ a: 1, b: undefined }).toEqual({ a: 1 })
    expect(new Point()).toStrictEqual(new Point())
    expect({ a: { b: 1, c: 2 } }).toMatchObject({ a: { b: 1 } })
    expect([{ a: 1 }]).toContainEqual({ a: 1 })
    expect('hello').toContain('ell')
    expect(new Set([1])).toContain(1)
    expect('hello').toMatch(/h.l/)
    expect(NaN).not.toBe(0)
  })
  test('toBe', () => expect({ a: 1 }).toBe({ a: 1 }))
  test('toBe of -0', () => expect(-0).toBe(0))
  test('toEqual', () => expect({ a: 1, b: [1, 2, 3], c: 'long text' }).toEqual({ a: 2, b: [1, 3], c: 'long text' }))
  test('toEqual of strings', () => expect('one line').toEqual('another line'))
  test('toEqual of lines', () => expect('a\nb\nc').toEqual('a\nx\nc'))
  test('toEqual of maps', () => expect(new Map([['a', 1]])).toEqual(new Map([['a', 2]])))
  test('toEqual of errors', () => expect(new Error('a', { cause: 1 })).toEqual(new Error('a', { cause: 2 })))
  test('toStrictEqual', () => expect(new Point()).toStrictEqual({ x: 1 }))
  test('toStrictEqual with a hole', () => expect([, 1]).toStrictEqual([undefined, 1]))
  test('not.toEqual', () => expect([1]).not.toEqual([1]))
  test('toMatchObject', () => expect({ a: 1, b: 2, c: { d: 3 } }).toMatchObject({ a: 2 }))
  test('toMatch', () => expect('hello').toMatch('bye'))
  test('toMatch of a number', () => expect(1).toMatch('1'))
  test('toContain', () => expect([1, 2]).toContain(3))
  test('toContainEqual', () => expect([{ a: 1 }]).toContainEqual({ a: 2 }))
  test('with a message', () => expect(1, 'the count').toBe(2))
})

describe('values', () => {
  test('passes', () => {
    expect(1).toBeTruthy()
    expect(0).toBeFalsy()
    expect(NaN).toBeNaN()
    expect(undefined).toBeUndefined()
    expect(null).toBeNull()
    expect(undefined).toBeNullable()
    expect(1).toBeDefined()
    expect('a').toBeTypeOf('string')
    expect(new Point()).toBeInstanceOf(Point)
    expect([1]).toHaveLength(1)
    expect({ a: { b: 1 } }).toHaveProperty('a.b', 1)
    expect(2).toBeGreaterThan(1)
    expect(2).toBeGreaterThanOrEqual(2)
    expect(1n).toBeLessThan(2n)
    expect(1).toBeLessThanOrEqual(1)
    expect(0.1 + 0.2).toBeCloseTo(0.3)
  })
  test('toBeTruthy', () => expect('').toBeTruthy())
  test('toBeFalsy', () => expect({}).toBeFalsy())
  test('toBeNaN', () => expect(1).toBeNaN())
  test('toBeUndefined', () => expect(null).toBeUndefined())
  test('toBeNull', () => expect(0).toBeNull())
  test('toBeNullable', () => expect(false).toBeNullable())
  test('toBeDefined', () => expect(undefined).toBeDefined())
  test('toBeTypeOf', () => expect(1).toBeTypeOf('string'))
  test('toBeInstanceOf', () => expect({}).toBeInstanceOf(Point))
  test('toHaveLength', () => expect('abc').toHaveLength(1))
  test('toHaveProperty', () => expect({ a: {} }).toHaveProperty(['a', 'b'], 'x'.repeat(60)))
  test('toBeGreaterThan', () => expect(1).toBeGreaterThan(2))
  test('toBeGreaterThanOrEqual', () => expect(1).toBeGreaterThanOrEqual(2))
  test('toBeLessThan', () => expect(2).toBeLessThan(1))
  test('toBeLessThanOrEqual', () => expect('2').toBeLessThanOrEqual(1))
  test('toBeCloseTo', () => expect(1.23).toBeCloseTo(1.2, 3))
})

describe('asymmetric', () => {
  test('passes', () => {
    expect({ a: 1, b: 'hello', c: [1, 2], d: 1.001, e: new Point() }).toEqual({
      a: expect.any(Number),
      b: expect.stringContaining('ell'),
      c: expect.arrayContaining([2]),
      d: expect.closeTo(1),
      e: expect.anything(),
    })
    expect('abc').toEqual(expect.stringMatching(/b/))
    expect({ a: 1 }).toEqual(expect.not.objectContaining({ a: 2 }))
    expect('abc').toEqual(expect.not.stringContaining('z'))
    expect('abc').toEqual(expect.not.stringMatching('z'))
    expect([1]).toEqual(expect.not.arrayContaining([2]))
    expect(1).toEqual(expect.not.closeTo(2))
  })
  test('any', () => expect({ a: '1', b: 2 }).toEqual({ a: expect.any(Number), b: 2 }))
  test('objectContaining', () => expect({ a: { b: 1, c: 2 }, d: 3 }).toEqual({ a: expect.objectContaining({ b: 2 }), d: 3 }))
  test('arrayContaining', () => expect([{ a: 1 }, { a: 2 }]).toEqual(expect.arrayContaining([{ a: 3 }])))
  test('stringContaining', () => expect({ a: 'x' }).toStrictEqual({ a: expect.stringContaining('y') }))
  test('schemaMatching', () => {
    const text = { '~standard': { version: 1, vendor: 'own', validate: (value: unknown) => (typeof value === 'string' ? { value } : { issues: [{ message: 'not a string' }] }) } }
    expect({ a: 'x' }).toEqual({ a: expect.schemaMatching(text as any) })
    expect({ a: 1 }).toEqual({ a: expect.schemaMatching(text as any) })
  })
  test('toSatisfy', () => {
    expect(2).toSatisfy((value: number) => value > 1)
    expect({ a: 1 }).toEqual({ a: expect.toSatisfy(Number.isInteger) })
    expect(1).toSatisfy((value: number) => value > 1, 'more than one')
  })
  test('toBeOneOf', () => {
    expect(1).toBeOneOf([1, 2])
    expect(1).toEqual(expect.toBeOneOf(new Set([1])))
    expect(3).toBeOneOf([1, expect.any(String)])
  })
})

describe('throwing', () => {
  test('passes', () => {
    expect(boom).toThrow()
    expect(boom).toThrow('boo')
    expect(boom).toThrowError(TypeError)
    expect(() => 1).not.toThrow()
  })
  test('toThrow', () => expect(() => 1).toThrow())
  test('toThrow text', () => expect(boom).toThrow('bang'))
  test('toThrow class', () => expect(boom).toThrow(RangeError))
  test('toThrow error', () => expect(boom).toThrow(new Error('bang')))
  test('toThrow object', () => expect(boom).toThrowError({ message: 'bang' }))
  test('not.toThrow', () => expect(boom).not.toThrow())
})

describe('spies', () => {
  test('passes', async () => {
    const mock = spy([1], [2])
    const other = spy([3])
    expect(mock).toHaveBeenCalled()
    expect(mock).toBeCalled()
    expect(mock).toHaveBeenCalledTimes(2)
    expect(mock).toBeCalledTimes(2)
    expect(mock).toHaveBeenCalledWith(1)
    expect(mock).toBeCalledWith(2)
    expect(mock).toHaveBeenNthCalledWith(1, 1)
    expect(mock).toHaveBeenLastCalledWith(2)
    expect(other).toHaveBeenCalledOnce()
    expect(other).toHaveBeenCalledExactlyOnceWith(3)
    expect(mock).toHaveBeenCalledBefore(other)
    expect(other).toHaveBeenCalledAfter(mock)
    expect(mock).toHaveReturned()
    expect(mock).toReturn()
    expect(mock).toHaveReturnedTimes(2)
    expect(mock).toReturnTimes(2)
    expect(mock).toHaveReturnedWith(1)
    expect(mock).toReturnWith(2)
    expect(mock).toHaveLastReturnedWith(2)
    expect(mock).toHaveNthReturnedWith(1, 1)
    const later = await resolved()
    expect(later).toHaveResolved()
    expect(later).toHaveResolvedTimes(2)
    expect(later).toHaveResolvedWith(1)
    expect(later).toHaveLastResolvedWith(2)
    expect(later).toHaveNthResolvedWith(1, 1)
    const chained = expect(mock)
    chained.called
    expect(other).calledOnce
    expect(mock).calledTwice
    expect(spy([1], [1], [1])).calledThrice
    expect(mock).callCount(2)
    expect(mock).calledWith(1)
    expect(other).calledOnceWith(3)
    expect(mock).lastCalledWith(2)
    expect(mock).nthCalledWith(2, 2)
    expect(mock).returnedWith(2)
    expect(mock).returnedTimes(2)
    expect(mock).lastReturnedWith(2)
    expect(mock).nthReturnedWith(1, 1)
    expect(mock).calledBefore(other)
    expect(other).calledAfter(mock)
  })
  // A method in Vitest 5, and a check of its own before.
  test('returned as a method', () => expect(spy([1])).returned(1))
  test('returned as a property', () => {
    expect(vi.fn()).returned
  })
  test('toHaveBeenCalled', () => expect(spy()).toHaveBeenCalled())
  test('not.toHaveBeenCalled', () => expect(spy([1, { a: 2 }])).not.toHaveBeenCalled())
  test('toHaveBeenCalledTimes', () => expect(spy([1])).toHaveBeenCalledTimes(2))
  test('toHaveBeenCalledOnce', () => expect(spy()).toHaveBeenCalledOnce())
  test('toHaveBeenCalledWith', () => expect(spy([{ a: 1 }, 'x'], [2])).toHaveBeenCalledWith({ a: 2 }, 'x'))
  test('toHaveBeenCalledExactlyOnceWith', () => expect(spy([1], [1])).toHaveBeenCalledExactlyOnceWith(1))
  test('toHaveBeenNthCalledWith', () => expect(spy([1])).toHaveBeenNthCalledWith(3, 1))
  test('toHaveBeenLastCalledWith', () => expect(spy([1], [2])).toHaveBeenLastCalledWith(1))
  test('toHaveBeenCalledBefore', () => expect(spy()).toHaveBeenCalledBefore(spy([1])))
  test('toHaveBeenCalledAfter', () => expect(spy([1])).toHaveBeenCalledAfter(spy()))
  test('toHaveReturned', () => expect(spy()).toHaveReturned())
  test('toHaveReturnedTimes', () => expect(spy([1])).toHaveReturnedTimes(2))
  test('toHaveReturnedWith', () => expect(spy([{ a: 1 }])).toHaveReturnedWith({ a: 2 }))
  test('toHaveLastReturnedWith', () => expect(spy([1], [2])).toHaveLastReturnedWith(1))
  test('toHaveNthReturnedWith', () => expect(spy([1])).toHaveNthReturnedWith(2, 1))
  test('toHaveResolved', () => expect(spy()).toHaveResolved())
  test('toHaveResolvedTimes', async () => expect(await resolved()).toHaveResolvedTimes(3))
  test('toHaveResolvedWith', async () => expect(await resolved()).toHaveResolvedWith(3))
  test('toHaveLastResolvedWith', async () => expect(await resolved()).toHaveLastResolvedWith(1))
  test('toHaveNthResolvedWith', async () => expect(await resolved()).toHaveNthResolvedWith(2, 1))
  test('of no spy', () => expect(() => 1).toHaveBeenCalled())
  test('toHaveBeenExhausted of no chain', () => expect(1).toHaveBeenExhausted())
})

describe('promises', () => {
  test('passes', async () => {
    await expect(Promise.resolve(1)).resolves.toBe(1)
    await expect(Promise.reject(new Error('no'))).rejects.toThrow('no')
    await expect(async () => boom()).rejects.toBeInstanceOf(TypeError)
    await expect.poll(() => 1).toBe(1)
  })
  test('resolves', async () => expect(Promise.resolve({ a: 1 })).resolves.toEqual({ a: 2 }))
  test('resolves of a rejection', async () => expect(Promise.reject(new Error('no'))).resolves.toBe(1))
  test('rejects', async () => expect(Promise.resolve(1)).rejects.toThrow())
  test('resolves of no promise', () => expect(1).resolves.toBe(1))
  test('poll', async () => expect.poll(() => 1, { timeout: 30, interval: 10 }).toBe(2))
  test('poll with a message', async () => expect.poll(() => 1, { timeout: 30, message: 'never two' }).toBe(2))
  test('not awaited', () => {
    expect(Promise.resolve(1)).resolves.toBe(1)
  })
})

describe('around assertions', () => {
  test('state', ({ expect }) => {
    expect.assertions(2)
    expect.hasAssertions()
    expect(expect.getState().currentTestName).toContain('state')
    expect.setState({ isExpectingAssertions: true })
    // The count before this `expect` itself.
    expect(expect.getState().assertionCalls).toBe(1)
  })
  test('assertions', () => {
    expect.assertions(2)
    expect(1).toBe(1)
  })
  test('hasAssertions', () => {
    expect.hasAssertions()
  })
  test('soft', () => {
    expect.soft(1).toBe(2)
    expect.soft({ a: 1 }).toEqual({ a: 2 })
    expect(1).toBe(1)
  })
  test('unreachable', () => expect.unreachable('here'))
  test('fail', () => expect.fail('on purpose'))
  test('assert', () => {
    expect.assert(true)
    assert.equal(1, 1)
    should()
    expect.assert(false, 'not true')
  })
  test('chai', () => {
    expect([1, 2]).to.be.an('array').that.includes(1)
    expect(new chai.Assertion(1)).toBeDefined()
    expect({ a: 1 }).to.deep.equal({ a: 2 })
  })
  test('withContext and withTest', (context) => {
    const assertion = expect(1) as any
    assertion.withTest(context.task).withContext({ message: 'from the context' }).toBe(2)
  })
})

describe('extended', () => {
  test('passes', async () => {
    expect.addEqualityTesters([])
    expect.addSnapshotSerializer({ test: () => false, serialize: () => '' })
    expect(2).toBeEven()
    expect({ a: 2 }).toEqual({ a: expect.toBeEven() })
    expect({ a: 1 }).toEqual({ a: expect.not.toBeEven() })
    await expect(1).toBeLater()
  })
  test('custom', () => expect(1).toBeEven())
  test('custom not', () => expect(2).not.toBeEven())
  test('custom inside', () => expect({ a: 1 }).toEqual({ a: expect.toBeEven() }))
  test('custom async', async () => expect(2).toBeLater())
})

describe('snapshots', () => {
  test('inline', () => {
    expect({ a: 1 }).toMatchInlineSnapshot(`
      {
        "a": 1,
      }
    `)
    expect(boom).toThrowErrorMatchingInlineSnapshot(`[TypeError: boom]`)
  })
  test('inline that differs', () => expect(1).toMatchInlineSnapshot(`2`))
  test('thrown that differs', () => expect(boom).toThrowErrorMatchingInlineSnapshot(`[Error: bang]`))
  // Refused before anything is written.
  test('matchSnapshot', () => expect(1).not.matchSnapshot())
  test('toMatchSnapshot', () => expect(1).not.toMatchSnapshot())
  test('toMatchFileSnapshot', async () => expect('a').not.toMatchFileSnapshot('unused.txt'))
  test('toThrowErrorMatchingSnapshot', () => expect(boom).not.toThrowErrorMatchingSnapshot())
})

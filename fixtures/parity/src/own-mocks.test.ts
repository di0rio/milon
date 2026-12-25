// Mock functions, spies, `vi.when` and `vi.mockObject`.
import { afterEach, describe, expect, test, vi } from 'vitest'

afterEach(() => vi.restoreAllMocks())

const relative = (orders: number[], first = orders[0]) => orders.map((order) => order - first)

describe('vi.fn', () => {
  test('records calls, contexts and results', () => {
    const mock = vi.fn((a: number, b: number) => a + b)
    const self = { mock }
    self.mock(1, 2)
    mock(3, 4)
    expect(mock.mock.calls).toEqual([[1, 2], [3, 4]])
    expect(mock.mock.lastCall).toEqual([3, 4])
    expect(mock.mock.contexts[0]).toBe(self)
    expect(mock.mock.results).toEqual([{ type: 'return', value: 3 }, { type: 'return', value: 7 }])
    expect(mock.mock.settledResults[1]).toEqual({ type: 'fulfilled', value: 7 })
    expect([mock.name, mock.length, mock.getMockName(), vi.isMockFunction(mock)]).toEqual(['Mock', 2, 'vi.fn()', true])
    expect(vi.fn(mock)).toBe(mock)
  })

  test('counts the order across mocks', () => {
    const a = vi.fn()
    const b = vi.fn()
    a()
    b()
    a()
    const first = a.mock.invocationCallOrder[0]
    expect(relative(a.mock.invocationCallOrder, first)).toEqual([0, 2])
    expect(relative(b.mock.invocationCallOrder, first)).toEqual([1])
  })

  test('uses the implementations in turn', () => {
    const mock = vi.fn(() => 'first')
    mock.mockReturnValueOnce('once').mockImplementationOnce(() => 'twice')
    expect([mock(), mock(), mock()]).toEqual(['once', 'twice', 'first'])
    mock.mockReturnValue('set')
    expect(mock()).toBe('set')
    mock.mockReset()
    expect(mock()).toBe('first')
    expect(mock.mock.calls).toHaveLength(1)
    const inside = mock.withImplementation(() => 'for now', () => expect(mock()).toBe('for now'))
    expect(inside).toBe(mock)
    expect(mock()).toBe('first')
  })

  test('resolves, rejects and throws', async () => {
    const mock = vi.fn()
    mock.mockResolvedValueOnce(1).mockRejectedValueOnce(new Error('no')).mockThrowOnce(new Error('thrown'))
    await expect(mock()).resolves.toBe(1)
    await expect(mock()).rejects.toThrow('no')
    expect(mock).toThrow('thrown')
    expect(mock.mock.results.map((result) => result.type)).toEqual(['return', 'return', 'throw'])
    expect(mock.mock.settledResults.map((result) => result.type)).toEqual(['fulfilled', 'rejected', 'rejected'])
  })

  test('works with new and with classes', () => {
    class Dog {
      static kind = 'dog'
      constructor(public name: string) {}
      bark() {
        return `${this.name} barks`
      }
    }
    const Mock = vi.fn(Dog)
    const dog = new Mock('Rex')
    expect(dog.bark()).toBe('Rex barks')
    expect(dog).toBeInstanceOf(Mock)
    expect(dog).toBeInstanceOf(Dog)
    expect(Mock.mock.instances[0]).toBe(dog)
    expect(Mock.kind).toBe('dog')
    const Short = vi.fn().mockReturnValue(1)
    expect(() => new Short()).toThrow('Cannot use `mockReturnValue` when called with `new`')
  })

  test('clears, resets and names', () => {
    const mock = vi.fn().mockName('mail').mockReturnValue(2)
    mock()
    vi.clearAllMocks()
    expect([mock.mock.calls.length, mock(), mock.getMockName()]).toEqual([0, 2, 'mail'])
    vi.resetAllMocks()
    expect([mock(), mock.getMockName()]).toEqual([undefined, 'vi.fn()'])
  })
})

describe('vi.spyOn', () => {
  test('replaces a method and gives it back', () => {
    const cart = { total: (price: number) => price * 2 }
    const original = cart.total
    const spy = vi.spyOn(cart, 'total')
    expect(cart.total(2)).toBe(4)
    expect([spy.name, spy.getMockName()]).toEqual(['total', 'total'])
    expect(vi.spyOn(cart, 'total')).toBe(spy)
    spy.mockReturnValue(0)
    expect(cart.total(2)).toBe(0)
    spy[Symbol.dispose]()
    expect(cart.total).toBe(original)
  })

  test('spies on inherited methods, getters and setters', () => {
    class Base {
      value = 1
      read() {
        return 'base'
      }
      get size() {
        return this.value
      }
      set size(next: number) {
        this.value = next
      }
    }
    const base = new Base()
    vi.spyOn(base, 'read').mockReturnValue('spy')
    const get = vi.spyOn(base, 'size', 'get').mockReturnValue(9)
    expect([base.read(), base.size]).toEqual(['spy', 9])
    get.mockRestore()
    const set = vi.spyOn(base, 'size', 'set')
    base.size = 5
    expect(set.mock.calls).toEqual([[5]])
    vi.restoreAllMocks()
    expect(Object.keys(base)).toEqual(['value'])
    expect(base.read()).toBe('base')
  })

  test('says what cannot be spied on', () => {
    const object: any = { a: 1, frozen: Object.freeze({ run() {} }) }
    expect(() => vi.spyOn(undefined as any, 'a')).toThrow('could not find an object to spy upon')
    expect(() => vi.spyOn(1 as any, 'a')).toThrow('Vitest cannot spy on a primitive value.')
    expect(() => vi.spyOn(object, 'b')).toThrow('The property "b" is not defined on the object.')
    expect(() => vi.spyOn(object, 'a')).toThrow('vi.spyOn() can only spy on a function. Received number.')
    expect(() => vi.spyOn(object.frozen, 'run')).toThrow('Cannot redefine property: run')
  })
})

describe('vi.when', () => {
  test('answers by the arguments', async () => {
    const mock = vi.fn((key: any) => `default ${key}`)
    const chain = vi.when(mock)
      .calledWith(1).thenReturnOnce('one').thenReturnOnce('uno')
      .calledWith({ deep: [2] }).thenResolve('two')
      .calledWith('boom').thenThrow(new Error('boom'))
    expect(vi.isWhenChain(chain)).toBe(true)
    expect([mock(1), mock(1), mock(1), mock(3)]).toEqual(['uno', 'one', 'default 1', 'default 3'])
    await expect(mock({ deep: [2] })).resolves.toBe('two')
    expect(() => mock('boom')).toThrow('boom')
  })

  test('can throw for unknown arguments', () => {
    const mock = vi.fn()
    vi.when(mock, { onUnmatched: 'throw' }).calledWith(1).thenReturn(true)
    expect(() => mock(2, 'x')).toThrow('vi.when: no behavior defined when called with [2, "x"]')
    expect(() => vi.when(mock).calledWith(1).thenReturn(1, { times: 0 })).toThrow('`times` option must be greater than 0')
  })
})

describe('vi.mockObject', () => {
  class Service {
    static create() {
      return new Service()
    }
    load() {
      return 'loaded'
    }
  }
  const source = () => ({
    version: 3,
    list: [1, 2],
    nested: { read: () => 'read' },
    get computed() {
      return 'computed'
    },
    Service,
  })

  test('mocks every function and empties arrays', () => {
    const mocked = vi.mockObject(source())
    expect([mocked.version, mocked.list, mocked.computed]).toEqual([3, [], undefined])
    expect(mocked.nested.read()).toBeUndefined()
    expect(mocked.Service.create()).toBeUndefined()
    const first = new mocked.Service()
    const second = new mocked.Service()
    expect(first.load()).toBeUndefined()
    expect(first.load).not.toBe(second.load)
    expect(vi.mocked(mocked.Service.prototype.load).mock.calls).toHaveLength(1)
    expect(vi.mocked(second.load).mock.calls).toHaveLength(0)
  })

  test('keeps the behaviour with spy', () => {
    const spied = vi.mockObject(source(), { spy: true })
    expect([spied.nested.read(), spied.computed, spied.list]).toEqual(['read', 'computed', [1, 2]])
    expect(new spied.Service().load()).toBe('loaded')
    expect(spied.nested.read).toHaveBeenCalledOnce()
  })
})

describe('failures', () => {
  test('a mock that was not called', () => {
    expect(vi.fn().mockName('send')).toHaveBeenCalled()
  })

  test('a spy called with other arguments', () => {
    const api = { get: (path: string) => path }
    const spy = vi.spyOn(api, 'get')
    api.get('/a')
    expect(spy).toHaveBeenCalledWith('/b')
  })
})

import { describe, expect, it } from 'vitest'
import { sum } from '@/uses-math'

enum Color {
  Red = 'red',
}

describe('failures', () => {
  it('shows a diff', () => {
    expect({ color: Color.Red, n: sum(1, 1) }).toEqual({ color: 'blue', n: 2 })
  })
  it('shows the cause', () => {
    throw new TypeError('outer', { cause: new Error('inner') })
  })
  it('uses a custom matcher', () => expect(3).toBeEven())
  it('times out', () => new Promise(() => {}))
  it('rejects', async () => {
    await Promise.reject(new Error('rejected'))
  })
  it('counts assertions', () => {
    expect.assertions(2)
    expect(1).toBe(1)
  })
  it('exits', () => process.exit(3))
})

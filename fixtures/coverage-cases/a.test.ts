import { expect, it } from 'vitest'
import named, { after, chosen, Color, Shape, Tools } from './src/kinds'
import { read, where } from './src/reads'

it('uses most of the code', async () => {
  const shape = new Shape('x')
  expect(shape.area()).toBe(4)
  expect(shape.label).toBe('x!')
  expect(await shape.later()).toBe('caught')
  expect([...shape.walk()]).toEqual([0, 2])
  expect(Tools.twice(2)).toBe(4)
  expect(Color.Green).toBe(5)
  expect(chosen()).toBe(-1)
  expect(named('b')).toBe(2)
  expect(after()).toBe('long')
  expect(read()).toBe(1)
  expect(where()).toBe(typeof document === 'undefined' ? 'node' : 'dom')
})

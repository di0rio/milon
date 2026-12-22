import { expect, it, vi } from 'vitest'
import Calculator, { twice } from './math'
import * as uses from './uses-math'

vi.mock('./math')

it('empties functions', () => expect(twice(2)).toBeUndefined())
it('empties classes', () => {
  const calculator = new Calculator()
  expect(calculator.add(1)).toBeUndefined()
  expect(vi.mocked(calculator.add)).toHaveBeenCalledWith(1)
})
it('spies on a namespace', () => {
  const spy = vi.spyOn(console, 'log').mockImplementation(() => {})
  console.log('hidden')
  expect(spy).toHaveBeenCalledOnce()
  expect(Object.keys(uses).sort()).toEqual(['calculate', 'read', 'sum'])
})

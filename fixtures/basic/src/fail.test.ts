import { expect, it } from 'vitest'

it('compares objects', () => {
  console.log('{"type":"fatal","message":"printed by a test"}')
  expect({ name: 'Rex', age: 3 }).toEqual({ name: 'Rex', age: 4 })
})

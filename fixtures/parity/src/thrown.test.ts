import { it } from 'vitest'

it('throws an object', () => {
  throw { code: 7, inner: { deep: true } }
})
it('throws a list', () => {
  throw [1, 2]
})
it('throws a cause that is an object', () => {
  throw new Error('outer', { cause: { code: 8 } })
})
it('throws its own cause', () => {
  const error = new Error('circle')
  error.cause = error
  throw error
})
it('still runs', () => {})
it('throws null', () => {
  throw null
})
it('throws a text', () => {
  throw 'text'
})

import counter, { load, esm, next } from 'counter-package'
import { Object as shadowed } from 'shadow-package'
import { expect, it } from 'vitest'

it('reads CommonJS as default and by name', () => expect(counter.next).toBe(next))
it('imports an ES module from CommonJS', async () => {
  const module = await load()
  expect(module.default.next).toBe(next)
  expect(module.value).toBe(1)
  module.bump()
  expect(module.value).toBe(2)
})
it('requires an ES module', () => expect(esm().next).toBe(next))
it('loads a package with its own Object', () => expect(shadowed('a')).toEqual({ name: 'a' }))

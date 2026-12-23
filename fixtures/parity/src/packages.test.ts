import counter, { load, esm, late, next, part } from 'counter-package'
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
it('has one copy of a file, however it is required', () => expect(late('part')).toBe(part))
it('requires an ES module by a path built late', () => expect(late('esm/late').name).toBe('module'))

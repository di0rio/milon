import counter, { load, esm, late, next, part } from 'counter-package'
import own, * as all from 'esm-package'
import { Object as shadowed } from 'shadow-package'
import { expect, it } from 'vitest'

it('reads CommonJS as default and by name', () => expect(counter.next).toBe(next))
it('imports the default and everything else at once', () => {
  expect([own.next, all.default]).toEqual([next, counter])
  expect(all.both).toEqual([next, next])
})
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
it('has one copy of a package for `import` and `require`', () => expect(require('../packages/node_modules/counter-package/index.js').next).toBe(next))
it('runs a file again that failed in `require`', () => {
  expect(() => require('./throws.cjs')).toThrow('not ready')
  expect(() => require('./throws.cjs')).toThrow('not ready')
})
it.for(['./counts.cjs', '../packages/node_modules/counter-package/index.js'])('loads %s again without its cache', path => {
  const first = require(path)
  expect(require(path)).toBe(first)
  delete require.cache[require.resolve(path)]
  expect(require(path)).not.toBe(first)
})

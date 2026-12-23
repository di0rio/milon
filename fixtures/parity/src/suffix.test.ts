import { expect, it } from 'vitest'
import { counter } from './glob/self'
// @ts-expect-error: a second copy of the same file
import { counter as other } from './glob/self?again'
import moduleInline from './box.module.css?inline'
import moduleStyles from './box.module.css'
import moduleCopy from './box.module.css?copy'
import plainInline from './plain.css?inline'
import plainRaw from './plain.css?raw'
import moduleRaw from './box.module.css?raw'

it('makes a second copy', () => {
  counter.value = 1
  expect(other.value).toBe(0)
})
it('names classes', () => expect([moduleStyles.box, moduleStyles['a-b'], moduleCopy.box]).toMatchSnapshot())
it('empties styles', () => expect([moduleInline, plainInline, plainRaw, moduleRaw.box]).toMatchSnapshot())

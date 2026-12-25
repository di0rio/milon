import { expect, inject, it } from 'vitest'

it('gets its own copy of what the setup provides', () => {
  const list = inject('list' as never) as number[]
  expect(list).toEqual([])
  list.push(1)
})

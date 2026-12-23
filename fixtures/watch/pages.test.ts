import { expect, it } from 'vitest'

it('sees every page', () => {
  expect(Object.keys(import.meta.glob('./pages/*.ts'))).toEqual(['./pages/one.ts'])
})

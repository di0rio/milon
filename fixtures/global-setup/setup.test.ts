import { expect, inject, it } from 'vitest'

it('sees the variables that the setup changed', () => {
  expect(process.env.FROM_SETUP).toBe('set')
  expect(process.env.DELETE_ME).toBeUndefined()
})

it('injects what the setup and the config provide', () => {
  expect(inject('port' as never)).toBe(1234)
  expect(inject('fromConfig' as never)).toBe('yes')
})

it('runs node with the flags of the config', () => {
  expect(typeof globalThis.gc).toBe('function')
})

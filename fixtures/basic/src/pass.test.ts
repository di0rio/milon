import { describe, expect, it } from 'vitest'

describe('math', () => {
  it('adds two numbers', () => {
    expect(1 + 1).toBe(2)
  })
  it.skip('is not ready', () => {})
})

let attempts = 0
it('passes on the second try', { retry: 1 }, () => {
  attempts += 1
  expect(attempts).toBe(2)
})

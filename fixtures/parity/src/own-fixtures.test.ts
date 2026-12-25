import { describe, expect, it, test as base } from 'vitest'
import { defineConfig } from 'vitest/config'
import { fn } from '@vitest/spy'
import { seen } from './circle-a'

it('loads the other parts of vitest', () => {
  expect(typeof defineConfig).toBe('function')
  expect(fn(() => 1)()).toBe(1)
})

it('reads a value too early in a circle of imports', () => {
  expect(seen).toEqual({ early: 'undefined', late: 'a' })
})

const test = base.extend<{ a: number; b: number }>({
  a: [async ({}, use) => use(1), { auto: true }],
  b: async ({ a }, use) => use(a + 1),
})
describe('hooks', () => {
  const hooks: string[] = []
  test.beforeEach(({ a, b }) => {
    hooks.push(`before ${a} ${b}`)
  })
  test.afterEach(({ a, b }) => {
    hooks.push(`after ${a} ${b}`)
  })
  test('uses the fixtures as they are', ({ b }) => {
    expect(b).toBe(2)
  })
  test.describe('changed', () => {
    test.override({ a: 10 })
    test('gives hooks from outside what override changed', ({ b }) => {
      expect(b).toBe(11)
      expect(hooks).toEqual(['before 1 2', 'after 1 2', 'before 10 11'])
    })
  })
})

let starts = 0
const shared = base.extend('slow', { scope: 'file' }, () => {
  starts += 1
  if (starts === 1) throw new Error('not ready')
  return starts
})
shared('starts a shared fixture again after it failed', { retry: 2 }, ({ slow }) => {
  expect(slow).toBe(2)
})
shared('keeps it once it works', ({ slow }) => {
  expect(slow).toBe(2)
})

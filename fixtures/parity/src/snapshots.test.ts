import { expect, it } from 'vitest'

it('matches a file', () => expect({ a: 1, b: ['x'] }).toMatchSnapshot())
it('matches inline', () => expect({ a: 1 }).toMatchInlineSnapshot(`
  {
    "a": 1,
  }
`))
it('fails when it differs', () => expect({ changed: true }).toMatchSnapshot())
it('matches an error', () => expect(() => { throw new Error('boom') }).toThrowErrorMatchingInlineSnapshot(`[Error: boom]`))

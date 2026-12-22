import { beforeAll, describe, it } from 'vitest'

describe('broken', () => {
  beforeAll(() => {
    throw new Error('hook failed')
  })
  it('does not run', () => {})
})
it('runs', () => {})

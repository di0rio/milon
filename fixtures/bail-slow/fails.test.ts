import { expect, it } from 'vitest'

// Long enough for the other file to start. Vitest misses a bail that comes before that.
it('fails', async () => {
  await new Promise(done => setTimeout(done, 1500))
  expect(1).toBe(2)
})

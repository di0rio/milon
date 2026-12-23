import { expect, it } from 'vitest'

// Long enough for the other file to start.
it('fails', async () => {
  await new Promise(done => setTimeout(done, 500))
  expect(1).toBe(2)
})

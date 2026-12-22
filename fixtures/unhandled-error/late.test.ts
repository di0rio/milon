import { it } from 'vitest'

it('passes, then throws outside the test', async () => {
  setTimeout(() => {
    throw new Error('thrown too late')
  })
  await new Promise(resolve => setTimeout(resolve, 20))
})

import { beforeEach, expect } from 'vitest'

globalThis.setupRuns = (globalThis.setupRuns ?? 0) + 1
expect.extend({ toBeEven: value => ({ pass: value % 2 === 0, message: () => `${value} is odd` }) })
beforeEach(context => {
  context.fromSetup = true
})

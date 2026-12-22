import { it } from 'vitest'

// Blocks the worker thread, so only killing the process stops it.
it('hangs', () => {
  for (;;);
})

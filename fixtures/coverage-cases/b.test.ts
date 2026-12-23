import { expect, it } from 'vitest'
import { more } from './src/more'

// The same worker can run both files, and both count.
it('uses the same module again', () => expect(more()).toBeTruthy())

import { it } from 'vitest'

it('is quick', () => {})
it('takes long', () => new Promise(done => setTimeout(done, 20_000)), 30_000)

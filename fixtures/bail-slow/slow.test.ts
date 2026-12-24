import { it } from 'vitest'

it('is quick', () => {})
it('takes long', () => new Promise(done => setTimeout(done, 60_000)), 90_000)

import { expectTypeOf, it } from 'vitest'
import { double } from './double'

// It fails on purpose.
it('gives a text', () => expectTypeOf(double(1)).toEqualTypeOf<string>())

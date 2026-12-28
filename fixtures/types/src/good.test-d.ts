import { expectTypeOf, it } from 'vitest'
import { double } from './double'

it('gives a number', () => expectTypeOf(double(1)).toEqualTypeOf<number>())

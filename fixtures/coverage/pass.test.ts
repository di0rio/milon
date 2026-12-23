import { expect, it } from 'vitest'
import { half } from './half'

it('passes', () => expect(half(true)).toBe(1))

import { expect, it } from 'vitest'
import { both } from './circular-a'
import { again } from './circular-b'

it('follows circles', () => expect([both(), again()]).toEqual(['ab', 'ba']))

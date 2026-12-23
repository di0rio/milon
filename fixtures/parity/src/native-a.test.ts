import { expect, it } from 'vitest'
import { next } from 'waiting-package'

it('gets a new copy of a package that only Node can load', () => expect(next()).toBe(1))

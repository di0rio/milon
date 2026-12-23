import { basename } from 'node:path'
import { expect, it } from 'vitest'

it('runs where Vitest was started', () => expect(basename(process.cwd())).toBe('cwd'))

import { expect, it } from 'vitest'

const pattern = './glob/pages/*.ts'
it('wants literals', () => expect(import.meta.glob(pattern)).toEqual({}))

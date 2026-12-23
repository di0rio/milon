/** @jsxRuntime automatic */
import { expect, it } from 'vitest'

it('lets the file choose the other runtime', () => expect(<p />).toBe('from the import source'))

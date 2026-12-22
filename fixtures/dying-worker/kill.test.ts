import { it } from 'vitest'

it('dies', () => process.kill(process.pid, 'SIGKILL'))

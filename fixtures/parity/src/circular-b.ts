import { a } from './circular-a'
export const b = () => 'b'
export const again = () => b() + a()
export function hoisted() { return 'h' }

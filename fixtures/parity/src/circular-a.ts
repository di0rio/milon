import { b } from './circular-b'
export const a = () => 'a'
export const both = () => a() + b()

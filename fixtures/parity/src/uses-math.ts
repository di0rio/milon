import Calculator, { add } from './math'
import { readFileSync } from 'node:fs'

export const sum = (...n: number[]) => n.reduce(add, 0)
export const calculate = () => new Calculator().add(2).total
export const read = () => readFileSync('/nothing', 'utf8')

export const add = (a: number, b: number): number => a + b
export const twice = (a: number) => add(a, a)
export default class Calculator {
  total = 0
  add(n: number) {
    this.total += n
    return this
  }
}

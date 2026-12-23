import { expect, it } from 'vitest'

const seen: string[] = []
const note = (_target: object, key: string) => void seen.push(key)

class Pet {
  @note name = 'Rex'
  @note greet(other: string) {
    return `${this.name} and ${other}`
  }
}

// `reflect-metadata` is not loaded, so the types that the compiler adds go nowhere.
it('decorates without reflect-metadata', () => {
  expect(new Pet().greet('Bob')).toBe('Rex and Bob')
  expect(seen).toEqual(['name', 'greet'])
})

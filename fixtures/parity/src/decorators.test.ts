import { expect, it } from 'vitest'

const seen: unknown[] = []
const mark = (name: string) => (_target: unknown, key?: string, at?: unknown) => void seen.push([name, key, typeof at])

@mark('class')
class Service {
  @mark('field') name = 'x'
  constructor(@mark('argument') private readonly other: string = 'y') {}
  @mark('method') run() {
    return this.name + this.other
  }
}

it('runs decorators', () => {
  expect(new Service().run()).toBe('xy')
  expect(seen).toEqual([['field', 'name', 'undefined'], ['method', 'run', 'object'], ['argument', undefined, 'number'], ['class', undefined, 'undefined']])
})

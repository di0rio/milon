export enum Color {
  Red,
  Green = 5,
}

export namespace Tools {
  export const twice = (n: number) => n * 2
  export function never() {
    return 1
  }
}

function tag(target: any, key: string) {
  Object.defineProperty(target, `${key}Tag`, { value: true })
}

export class Shape {
  static made = 0
  #secret = 1
  constructor(
    public name: string,
    private size = 2,
  ) {
    Shape.made++
  }
  @tag area() {
    return this.size > 1 ? this.size ** 2 : this.#secret
  }
  get label() {
    return `${this.name}!`
  }
  async later() {
    try {
      await Promise.reject(new Error('x'))
    } catch {
      return 'caught'
    } finally {
      this.size++
    }
  }
  *walk() {
    for (let i = 0; i < this.size; i++) {
      if (i === 1) continue
      yield i
    }
  }
}

export const pick = (v?: { a?: { b?: number } }) => v?.a?.b ?? -1

export default function named(kind: string) {
  switch (kind) {
    case 'a':
      return 1
    case 'b': {
      const x = 2
      return x
    }
    default:
      throw new Error(kind)
  }
}

/* v8 ignore next -- @preserve */
export function skipped() { return 'never' }

export { pick as chosen }
export * from './more'

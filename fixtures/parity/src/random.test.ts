import { expect, it } from 'vitest'
import { random, value } from './random'

// Each test fails with everything that `expect` said about random values, and both engines must say
// the same. `SEEDS` looks further: `SEEDS=5000 cargo test native_engine_agrees`.
const seeds = Number(process.env.SEEDS ?? 200)
const clean = (text: string) => text.replace(/\u001B\[\d+m/g, '')

function said(run: () => void) {
  try {
    run()
    return 'passes'
  } catch (error: any) {
    return clean(`${error?.name}: ${error?.message}\n${error?.diff ?? ''}`)
  }
}

for (const part of [0, 1, 2, 3]) {
  it(`says the same about random values ${part}`, { timeout: 60_000 }, () => {
    const all: string[] = []
    for (let seed = part * seeds; seed < (part + 1) * seeds; seed++) {
      const make = (it: number) => value(random(it), 3)
      const r = random(seed * 7)
      // Often the same value made again, or one from a near seed.
      const [a, b] = [make(seed), make(r.next() < 0.4 ? seed : seed + Math.floor(r.next() * 9))]
      const E: any = expect
      const tries: Record<string, () => void> = {
        toEqual: () => E(a).toEqual(b), toStrictEqual: () => E(a).toStrictEqual(b), notEqual: () => E(a).not.toEqual(b),
        toMatchObject: () => E(a).toMatchObject(b), toContainEqual: () => E([a, 1]).toContainEqual(b), toBe: () => E(a).toBe(b),
        contain: () => E(a).toEqual(E.objectContaining(b)), arr: () => E(a).toEqual(E.arrayContaining(Array.isArray(b) ? b : [b])),
        prop: () => E(a).toHaveProperty('a', b), throws: () => E(() => { throw a }).toThrow(b), truthy: () => E(a).toBeTruthy(), len: () => E(a).toHaveLength(2),
        snap: () => E(a).toMatchInlineSnapshot('x'),
      }
      for (const [name, run] of Object.entries(tries)) all.push(`${seed} ${name} ${said(run)}`)
    }
    throw new Error(all.join('\n'))
  })
}

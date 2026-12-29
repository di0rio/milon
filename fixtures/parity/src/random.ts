/** The same values for the same seed. */
export function random(seed: number) {
  let state = seed + 1
  const next = () => {
    state = (state + 0x6d2b79f5) | 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
  const pick = <T>(list: T[]): T => list[Math.floor(next() * list.length)]!
  return { next, pick }
}

class Point { constructor(public x?: unknown, public y?: unknown) {} }
class Same { constructor(public x?: unknown, public y?: unknown) {} }
class Hidden { #secret = 1; get size() { return 1 } value: unknown; constructor(value: unknown) { this.value = value } }
const shared = Symbol('shared')
const call = () => {}

/** A value as tests have them, with others inside down to `depth`. */
export function value({ next, pick }: ReturnType<typeof random>, depth: number): any {
  const inner = () => value({ next, pick }, depth - 1)
  const many = () => Array.from({ length: Math.floor(next() * 4) }, inner)
  const flat = [
    () => pick([0, -0, 1, -1.5, NaN, Infinity, 1e21, 12345678901234567890n, 0n, 1n]),
    () => pick(['', 'a', 'b', 'a\nb', '"q"', "it's", '`t`', '\\', '日本', 'a long text that goes on and on, more than forty letters']),
    () => pick([true, false, null, undefined, null, undefined]),
    () => pick<any>([shared, Symbol.iterator, Symbol('other'), call, class {}, function named() {}, Math.max]),
    () => new Date(pick([0, 1e12, NaN])),
    () => pick([/a/g, /a/, /b/i]),
    () => pick<any>([new Boolean(true), new Number(1), new String('a'), Object(1n)]),
    () => pick<any>([new Uint8Array([1, 2]), new Uint8Array([1, 3]), new Float32Array([1]), new ArrayBuffer(2), new DataView(new ArrayBuffer(1)), Buffer.from('ab')]),
    () => pick<any>([new URL('http://a.b/c'), new URL('http://a.b/d'), new URLSearchParams('a=1')]),
  ]
  if (depth <= 0) return pick(flat)()
  const deep = [
    many, many,
    () => Object.fromEntries(many().map((it, at) => [pick(['a', 'b', 'c', 'a-b', '0', String(at)]), it])),
    () => Object.fromEntries(many().map(it => [pick(['a', 'b', 'c']), it])),
    () => new Map(many().map(it => [pick<any>(['a', 'b', 1, { k: 1 }]), it])),
    () => new Set(many()),
    () => new Point(inner(), inner()),
    () => new Same(inner(), inner()),
    () => new Hidden(inner()),
    () => Object.assign(Object.create(null), { a: inner() }),
    () => ({ [shared]: inner(), a: undefined }),
    () => { const list: any[] = []; list[2] = inner(); return list },
    () => { const loop: any = { a: inner() }; loop.self = loop; return loop },
    () => Object.assign(new Error(pick(['a', 'b'])), pick<any>([{}, { code: inner() }])),
    () => new TypeError('a', { cause: inner() }),
    () => new AggregateError([inner()], 'all'),
    () => ({ get a() { return 1 }, b: inner() }),
    () => Object.defineProperty({ a: inner() }, 'hidden', { value: 1, enumerable: false }),
    () => Object.assign([inner()], { extra: 1 }),
    () => new WeakMap(), () => new Promise(() => {}), () => (function () { return arguments })(),
  ]
  return next() < 0.35 ? pick(flat)() : pick<any>(deep)()
}

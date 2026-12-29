import { builtinModules } from 'node:module'

/** Not for tests, or they warn when something loads them. */
const LEFT_OUT = /^_|^node:|\/posix$|^(sys|punycode|domain|wasi|repl|trace_events|test|inspector|sqlite|constants)/

/** Everything whose members a test can replace: modules of Node.js, classes and their prototypes. */
export function holders() {
  const found = new Map<object, string>()
  const add = (value: any, name: string) => {
    if (value === null || (typeof value !== 'object' && typeof value !== 'function') || found.has(value)) return
    if (typeof value === 'object' || /^[A-Z]/.test(value.name)) found.set(value, name)
    if (typeof value === 'function' && value.prototype && /^[A-Z]/.test(value.name)) found.set(value.prototype, `${name}.prototype`)
  }
  for (const name of builtinModules.filter(name => !LEFT_OUT.test(name))) {
    const module = process.getBuiltinModule(name)
    add(module, name)
    for (const [key, { value }] of Object.entries(Object.getOwnPropertyDescriptors(module))) if (/^[A-Z]/.test(key) && typeof value === 'function') add(value, `${name}.${key}`)
  }
  for (const key of Object.getOwnPropertyNames(globalThis)) {
    const value = Object.getOwnPropertyDescriptor(globalThis, key)?.value
    if (/^[A-Z]/.test(key)) add(value, key)
  }
  const iterators = [[], new Map(), new Set(), ''].map(it => (it as any)[Symbol.iterator]())
  for (const it of [...iterators, ''.matchAll(/a/g), (function* () {})(), (async function* () {})()]) {
    const near = Object.getPrototypeOf(it)
    add(near[Symbol.toStringTag] ? near : Object.getPrototypeOf(near), `the prototype of ${Object.prototype.toString.call(it)}`)
  }
  return found
}

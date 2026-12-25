// The mocked copy of a module or an object, with the rules of Vitest's
// automocker.

import { createMockInstance } from './spy.mjs'

// `globals` are the constructors of the environment of the test, which can
// differ from the ones of Node.js.
export function automock(object, { type = 'automock', globals = globalThis, into = {} } = {}) {
  const spy = type === 'autospy'
  // Original values to their copies, for shared and cyclic objects.
  const copies = new Map()
  const links = []

  const copyInto = (source, target) => {
    const isModule = tag(source) === 'Module' || !!source.__esModule
    for (const { key, descriptor } of members(source, isModule, globals)) {
      // Modules give their exports as getters, so those are read.
      if (!isModule && descriptor.get) copyAccessor(target, key, descriptor, spy)
      else if (!isFixed(source[key], key)) copyValue(source, target, key)
    }
  }

  const copyValue = (source, target, key) => {
    const value = source[key]
    if (copies.has(value)) {
      links.push(() => write(target, key, copies.get(value)))
      return
    }
    if (Array.isArray(value)) {
      write(target, key, spy ? value.map(copyItem) : [])
      return
    }
    const kind = tag(value)
    const isFunction = kind.includes('Function') && typeof value === 'function'
    const isPrototype = key === 'prototype' && typeof source === 'function' && typeof value === 'object' && value !== null
    // A spy changes the parent of a prototype without methods, so the copy
    // must not share it with the original.
    if (isPrototype && spy && methodsOf(value).length === 0) return
    if ((!isFunction || value._isMockFunction) && kind !== 'Object' && kind !== 'Module' && !isPrototype) {
      write(target, key, value)
      return
    }
    if (spy && kind === 'Module') {
      // `export * as ns` gives a sealed namespace. Spies need a plain object.
      const namespace = Object.create(null)
      Object.defineProperty(namespace, Symbol.toStringTag, { value: 'Module', configurable: true, writable: true })
      if (!write(target, key, namespace)) return
    } else if (!write(target, key, isFunction || spy ? value : {})) {
      return
    }
    if (isFunction) target[key] = mockFunction(target[key], spy)
    copies.set(value, target[key])
    copyInto(value, target[key])
  }

  const copyItem = (item) => {
    if (item && typeof item === 'object') {
      const copy = {}
      copyInto(item, copy)
      return copy
    }
    return typeof item === 'function' ? mockFunction(item, spy) : item
  }

  copyInto(object, into)
  for (const link of links) link()
  return into
}

function mockFunction(value, spy) {
  return createMockInstance({
    name: value.name,
    prototypeMembers: value.prototype ? methodsOf(value.prototype) : [],
    originalImplementation: spy ? value : undefined,
    keepMembersImplementation: spy,
  })
}

// Getters and setters do nothing, unless the module is only spied on.
function copyAccessor(target, key, descriptor, spy) {
  try {
    Object.defineProperty(target, key, spy
      ? descriptor
      : {
          configurable: descriptor.configurable,
          enumerable: descriptor.enumerable,
          get: () => {},
          set: descriptor.set ? () => {} : undefined,
        })
  } catch {
    // The copy already has a property that cannot change.
  }
}

function write(target, key, value) {
  try {
    target[key] = value
    return true
  } catch {
    return false
  }
}

function tag(value) {
  return Object.prototype.toString.call(value).slice(8, -1)
}

// Parts of functions and patterns that belong to the language.
function isFixed(value, key) {
  if (key === 'arguments' || key === 'caller' || key === 'callee' || key === 'name' || key === 'length') {
    return /^(Async)?(Generator)?Function$/.test(tag(value))
  }
  if (key === 'source' || key === 'global' || key === 'ignoreCase' || key === 'multiline') return tag(value) === 'RegExp'
  return false
}

function ownKeys(object) {
  return [...Object.getOwnPropertyNames(object), ...Object.getOwnPropertySymbols(object)]
}

// Own and inherited members, without those that every object or function has.
function members(object, isModule, globals) {
  const stops = [globals.Object.prototype, globals.Function.prototype, globals.RegExp.prototype]
  const found = new Map()
  for (let owner = object; owner && !stops.includes(owner); owner = Object.getPrototypeOf(owner)) {
    for (const key of ownKeys(owner)) {
      const descriptor = Object.getOwnPropertyDescriptor(owner, key)
      if (descriptor) found.set(key, { key, descriptor })
    }
  }
  // An interop module can leave `default` out of its keys.
  if (isModule && !found.has('default') && 'default' in object) {
    const descriptor = Object.getOwnPropertyDescriptor(object, 'default')
    if (descriptor) found.set('default', { key: 'default', descriptor })
  }
  return [...found.values()]
}

// The methods that each instance gets a copy of.
function methodsOf(prototype) {
  return ownKeys(prototype).filter((key) => {
    const descriptor = Object.getOwnPropertyDescriptor(prototype, key)
    return !descriptor.get && tag(descriptor.value).includes('Function') && !isFixed(descriptor.value, key)
  })
}

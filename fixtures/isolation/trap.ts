import fs from 'node:fs'
import http from 'node:http'
import net from 'node:net'
import dns from 'node:dns'
import events from 'node:events'
import Module from 'node:module'
import zlib from 'node:zlib'
import { expect, it, vi } from 'vitest'
import { holders } from './holders'

const gen = Object.getPrototypeOf(function* () {}) as any
const checks: Record<string, () => unknown> = {
  stdout: () => String(process.stdout.write).includes('LEAK'),
  stderr: () => String(process.stderr.write).includes('LEAK'),
  console: () => String(console.log).includes('LEAK'),
  consoleInfo: () => String(console.info).includes('LEAK'),
  moduleLoad: () => (Module as any)._load.LEAK,
  zlib: () => (zlib as any).LEAK,
  agent: () => (http.Agent.prototype as any).LEAK,
  globalAgent: () => String(http.globalAgent.getName).includes('LEAK'),
  socket: () => (net.Socket.prototype as any).LEAK,
  maxListeners: () => events.defaultMaxListeners === 99,
  dns: () => dns.getDefaultResultOrder() === 'ipv4first',
  fsp: () => (fs.promises as any).LEAK,
  gen: () => gen.LEAK,
  intl: () => (Intl.DateTimeFormat.prototype as any).LEAK,
  url: () => (URL.prototype as any).LEAK,
  headers: () => (Headers.prototype as any).LEAK,
  blob: () => (Blob.prototype as any).LEAK,
  textEncoder: () => (TextEncoder.prototype as any).LEAK,
  abortStatic: () => (AbortSignal as any).LEAK,
  perf: () => (performance as any).LEAK,
  crypto: () => (crypto as any).LEAK,
  subtle: () => (crypto.subtle as any).LEAK,
  buffer: () => (Buffer.prototype as any).LEAK,
  argv: () => process.argv.includes('LEAK'),
  stdin: () => String(process.stdin.setEncoding).includes('LEAK'),
  symbolFor: () => (globalThis as any)[Symbol.for('LEAK')],
  release: () => (process.release as any).LEAK,
  title: () => process.title === 'LEAK',
  umask: () => process.umask() === 0o077,
  reqcache: () => process.getBuiltinModule('module').createRequire(import.meta.url)('./data.json').LEAK,
  wasm: () => (WebAssembly.Module as any).LEAK,
  stats: () => (fs.Stats.prototype as any).LEAK,
  emitter: () => (events.prototype as any).LEAK,
  fetch: () => String(globalThis.fetch).includes('LEAK'),
  cwd: () => process.cwd().endsWith('node_modules'),
  fakeTimers: () => vi.isFakeTimers(),
  date: () => new Date().getFullYear() < 2001,
  now: () => String(Date.now).includes('LEAK'),
  arrayProto: () => (Array.prototype as any).LEAK,
  stdoutListeners: () => process.stdout.listenerCount('resize') > 0,
  processListeners: () => process.listeners('unhandledRejection').some(l => String(l).includes('LEAK')),
  everything: () => [...holders()].filter(([holder]) => Object.hasOwn(holder, 'MARK')).map(([, name]) => name).join(', '),
  readOnly: () => !Object.getOwnPropertyDescriptor(Math, 'max')!.writable,
  hidden: () => !Object.getOwnPropertyDescriptor(fs, 'readFileSync')!.enumerable,
  prototype: () => Object.getPrototypeOf(Math) !== Object.prototype,
  session: () => (globalThis as any).sessionStorage?.getItem('LEAK'),
  mocked: async () => ((await import('node:os')) as any).LEAK,
}
for (const [name, check] of Object.entries(checks)) it(`clean ${name}`, async () => expect(await check()).toBeFalsy())
it('says where it runs', () => { process.stdout.write(`PROCESS ${process.pid}\n`) })
it('makes a mess', () => {
  for (const holder of holders().keys()) if (Object.isExtensible(holder)) Object.defineProperty(holder, 'MARK', { value: true, configurable: true })
  ;(globalThis as any).sessionStorage?.setItem('LEAK', 'yes')
  Object.defineProperty(Math, 'max', { writable: false })
  Object.defineProperty(fs, 'readFileSync', { enumerable: false })
  Object.setPrototypeOf(Math, { LEAK: true })
  const real = process.stdout.write.bind(process.stdout)
  process.stdout.write = function LEAK(...a: any) { return (real as any)(...a) } as any
  const realE = process.stderr.write.bind(process.stderr)
  process.stderr.write = function LEAK(...a: any) { return (realE as any)(...a) } as any
  console.log = function LEAK() {}
  console.info = function LEAK() {}
  const load = (Module as any)._load
  ;(Module as any)._load = Object.assign(function (this: any, ...a: any) { return load.apply(this, a) }, { LEAK: true })
  for (const o of [zlib, http.Agent.prototype, net.Socket.prototype, fs.promises, gen, Intl.DateTimeFormat.prototype, URL.prototype, Headers.prototype, Blob.prototype, TextEncoder.prototype, AbortSignal, performance, crypto, crypto.subtle, Buffer.prototype, process.release, WebAssembly.Module, fs.Stats.prototype, events.prototype]) (o as any).LEAK = true
  http.globalAgent.getName = function LEAK() { return '' }
  process.stdin.setEncoding = function LEAK(this: any) { return this } as any
  events.defaultMaxListeners = 99
  dns.setDefaultResultOrder('ipv4first')
  process.argv.push('LEAK')
  ;(globalThis as any)[Symbol.for('LEAK')] = true
  process.title = 'LEAK'
  process.umask(0o077)
  process.getBuiltinModule('module').createRequire(import.meta.url)('./data.json').LEAK = true
  globalThis.fetch = function LEAK() {} as any
  process.chdir('..')
  Date.now = function LEAK() { return 0 }
  ;(Array.prototype as any).LEAK = true
  process.stdout.on('resize', () => {})
  process.on('unhandledRejection', function LEAK() {})
  vi.doMock('node:os', () => ({ LEAK: true }))
  vi.useFakeTimers()
  vi.setSystemTime(new Date(2000, 0, 1))
})

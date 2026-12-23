import { describe, expect, it } from 'vitest'
import { parent, siblings } from './glob/self'

const names = (modules: Record<string, unknown>) => Object.keys(modules)
const loaded = async (modules: Record<string, () => Promise<unknown>>) =>
  Object.fromEntries(await Promise.all(Object.entries(modules).map(async ([key, load]) => [key, await load()])))

describe('import.meta.glob', () => {
  it('loads when asked', async () => expect(await loaded(import.meta.glob('./glob/pages/*.ts'))).toMatchSnapshot())
  it('loads at once', () => expect(import.meta.glob('./glob/pages/*.ts', { eager: true })).toMatchSnapshot())
  it('takes one export', async () => {
    expect(import.meta.glob<string>('./glob/pages/?.ts', { eager: true, import: 'default' })).toMatchSnapshot()
    expect(await loaded(import.meta.glob('./glob/pages/?.ts', { import: 'page' }))).toMatchSnapshot()
    expect(import.meta.glob('./glob/pages/a.ts', { eager: true, import: '*' })).toMatchSnapshot()
  })
  it('gives text', async () => {
    expect(import.meta.glob('./glob/pages/a.ts', { query: '?raw', import: 'default', eager: true })).toMatchSnapshot()
    expect(import.meta.glob('./glob/pages/a.ts', { query: 'raw', eager: true })).toMatchSnapshot()
    expect(await loaded(import.meta.glob('./glob/pages/b.ts', { as: 'raw' }))).toMatchSnapshot()
    expect(import.meta.glob('./glob/pages/b.ts', { query: { foo: 1, bar: true }, eager: true })).toMatchSnapshot()
  })
  it('leaves out what is negated', () => expect(names(import.meta.glob([
    './glob/pages/**/*.ts', '!./glob/pages/sub/deep/*', '!**/_*.ts', './glob/more/*.{tsx,js}',
  ]))).toMatchSnapshot())
  it('starts at the root', () => expect(names(import.meta.glob('/src/glob/pages/**/*.ts'))).toMatchSnapshot())
  it('follows aliases', () => expect(names(import.meta.glob(['@/glob/pages/*.ts', '!@/glob/pages/a.ts']))).toMatchSnapshot())
  it('takes a base', async () => {
    expect(await loaded(import.meta.glob(['./?.ts', './sub/**/*.ts'], { base: './glob/pages' }))).toMatchSnapshot()
    expect(names(import.meta.glob(['./more/*', './pages/a.ts'], { base: '/src/glob' }))).toMatchSnapshot()
  })
  it('can see everything', () => expect(names(import.meta.glob('./glob/pages/**/*.ts', { exhaustive: true }))).toMatchSnapshot())
  it('finds hidden files by name', () => expect(names(import.meta.glob(['./glob/pages/.*.ts', './glob/pages/.dot/*.ts']))).toMatchSnapshot())
  it('can ignore case', () => expect(names(import.meta.glob('./glob/pages/A.ts', { caseSensitive: false }))).toMatchSnapshot())
  it('gives only names or only values', () => {
    expect(Object.keys(import.meta.glob('./glob/pages/*.ts', { eager: true }))).toMatchSnapshot()
    expect(Object.values(import.meta.glob('./glob/pages/?.ts', { eager: true, import: 'page' }))).toMatchSnapshot()
  })
  it('works in other files, without the file itself', () => expect([siblings, parent]).toMatchSnapshot())
  // Fails on purpose: both engines must point at the same line.
  it('keeps lines', () => {
    const modules = import.meta.glob([
      './glob/pages/*.ts',
    ], {
      eager: true,
    })
    expect(names(modules)).toEqual([])
  })
})

describe('import() with a template', () => {
  const name = 'b'
  const folder = 'sub'
  it('finds the file', async () => expect(await import(`./glob/pages/${name}.ts`)).toMatchSnapshot())
  it('joins parts', async () => {
    expect((await import(`./glob/pages/${folder + '/c'}.ts`).catch(error => error.message))).toMatchSnapshot()
    expect((await import(`./glob/pages/${folder}/${'c' as string}.ts`)).page).toBe('sub/c')
  })
  it('gives text', async () => expect((await import(`./glob/pages/${name}.ts?raw`)).default).toMatchSnapshot())
  it('follows aliases', async () => expect((await import(`@/glob/pages/${name}.ts`)).page).toBe('b'))
  it('leaves what Vite leaves', async () => {
    const whole = './glob/pages/a'
    expect((await import(`${whole}.ts`)).page).toBe('a')
    expect((await import(`./glob/pages/a.ts`)).page).toBe('a')
  })
  it('knows the files', async () => {
    const missing = 'nothing'
    await expect(import(`./glob/pages/${missing}.ts`)).rejects.toThrowErrorMatchingSnapshot()
  })
  it('knows one level', async () => {
    const deep = 'sub/deep/d'
    await expect(import(`./glob/pages/${deep}.ts`)).rejects.toThrowErrorMatchingSnapshot()
  })
})

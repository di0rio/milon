import { expect, it } from 'vitest'
import styles from './box.module.css'
import data, { list } from './data.json'
import icon from './icon.svg'
import note from './note.txt?raw'
import url from './icon.svg?url'
import './plain.css'

it('reads data', () => expect([data.name, list, data['not-a-name']]).toEqual(['data', [1, 2], true]))
it('reads styles', () => expect(typeof styles).toBe('object'))
it('gives addresses', () => expect([icon, url]).toEqual(['/src/icon.svg', '/src/icon.svg']))
it('gives text', () => expect(note).toBe('plain text'))
it('knows where it is', () => {
  expect(import.meta.url).toMatch(/^file:.*files\.test\.ts$/)
  expect(import.meta.dirname).toBe(__dirname)
  expect(import.meta.env.MODE).toBe('test')
  expect(import.meta.env.DEV).toBe(true)
  expect(process.env.NODE_ENV).toBe('test')
})
it('imports by a name built at run time', async () => {
  const name = `${import.meta.dirname}/math`
  expect((await import(name)).add(1, 1)).toBe(2)
})

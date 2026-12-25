import { describe, expect, it } from 'vitest'

class Box {
  size = 2
  items = new Set(['a'])
}

const value = () => ({
  text: 'back`tick \\ ${not} "quoted"\r\nnext',
  numbers: [1, -0, 10n, NaN],
  map: new Map([[{ id: 1 }, new Date(0)]]),
  box: new Box(),
  regex: /a.b\\/g,
  nothing: [undefined, null, {}, []],
})

describe('own snapshots', () => {
  it('in the file', () => {
    expect(value()).toMatchSnapshot()
    expect('one\ntwo').toMatchSnapshot('with a hint')
    expect(new Error('boom', { cause: 'why' })).toMatchSnapshot()
  })
  // Numbers in names sort as numbers.
  for (const name of ['case 10', 'case 9', 'Case', '_case']) it(name, () => expect(name).toMatchSnapshot())
  it('with properties', () => {
    expect({ id: Math.random(), name: 'x' }).toMatchSnapshot({ id: expect.any(Number) })
    expect({ at: new Date(), list: [1] }).toMatchInlineSnapshot({ at: expect.any(Date) }, `
      {
        "at": Any<Date>,
        "list": [
          1,
        ],
      }
    `)
  })
  it('inline', async () => {
    expect(value().text).toMatchInlineSnapshot(`
      "back\`tick \\ \${not} "quoted"
      next"
    `)
    await expect(Promise.resolve([new Box()])).resolves.toMatchInlineSnapshot(`
      [
        Box {
          "items": Set {
            "a",
          },
          "size": 2,
        },
      ]
    `)
  })
  it('thrown', async () => {
    expect(() => { throw new TypeError('bad') }).toThrowErrorMatchingSnapshot()
    expect(() => { throw new Error('two\nlines') }).toThrowErrorMatchingInlineSnapshot(`
      [Error: two
      lines]
    `)
    await expect(Promise.reject(new Error('later'))).rejects.toThrowErrorMatchingInlineSnapshot(`[Error: later]`)
  })
  // A file that is there already, so that a run has nothing to write.
  it('in another file', async () => {
    await expect('plain text').toMatchFileSnapshot('./note.txt')
  })
  it('fails in another file', async () => {
    await expect('other text').toMatchFileSnapshot('./note.txt')
  })
  it('fails in the file', () => expect({ changed: true, list: [1, 2, 4] }).toMatchSnapshot())
  it('fails inline', () => expect('new\nvalue').toMatchInlineSnapshot(`
    "old
    value"
  `))
  it('fails on a property', () => expect({ id: 'x' }).toMatchSnapshot({ id: expect.any(Number) }))
  it('fails on a thrown error', () => expect(() => { throw new Error('new') }).toThrowErrorMatchingInlineSnapshot(`[Error: old]`))
  it('fails without a function', () => expect(1).toThrowErrorMatchingSnapshot())
  it('fails with not', () => expect(1).not.toMatchSnapshot())
})

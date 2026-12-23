import * as chai from 'chai'
import { expect, it, vi } from 'vitest'
it('clean matcher', () => { expect(() => (expect(1) as any).toBeLeaked()).toThrow() })
it('clean serializer', () => { expect({ leak: 1 }).toMatchInlineSnapshot(`
  {
    "leak": 1,
  }
`) })
it('clean equality tester', () => { expect({ a: 1 }).not.toEqual({ a: 2 }) })
it('clean chai', () => { expect((chai.Assertion.prototype as any).leaked).toBeUndefined() })
it('clean chai config', () => { expect(chai.config.truncateThreshold).not.toBe(3) })
it('clean config', async () => { await new Promise(r => setTimeout(r, 60)); expect(1).toBe(1) })
it('clean mock calls', () => { expect(vi.isMockFunction(Math.max)).toBe(false) })
it('clean state', () => { expect((expect.getState() as any).leak).toBeUndefined() })
it('clean stub', () => { expect(process.env.STUB).toBeUndefined() })
it('clean symbols', () => { expect((expect as any).LEAK).toBeUndefined(); expect((vi as any).LEAK).toBeUndefined() })
it('clean config serializer', () => { expect({ cfg: 1, over: 1 }).toMatchInlineSnapshot(`CFG`) })
it('mess', () => {
  expect.extend({ toBeLeaked: () => ({ pass: true, message: () => '' }) })
  expect.addSnapshotSerializer({ test: v => v && v.leak, serialize: () => 'LEAK' })
  expect.addEqualityTesters([() => true])
  chai.use(c => c.Assertion.addMethod('leaked', () => {}))
  chai.config.truncateThreshold = 3
  expect.addSnapshotSerializer({ test: v => v && v.over, serialize: () => 'OVER' })
  expect.addSnapshotSerializer({ test: v => v && v.old, print: (v: any, print: any, indent: any) => 'OLD ' + print(v.old) + indent('x') } as any)
  expect({ cfg: 1, over: 1 }).toMatchInlineSnapshot(`OVER`)
  expect({ old: { cfg: 1 } }).toMatchInlineSnapshot(`OLD CFG  x`)
  vi.setConfig({ testTimeout: 30 })
  vi.spyOn(Math, 'max')
  expect.setState({ leak: 1 } as any)
  vi.stubEnv('STUB', '1')
  ;(expect as any).LEAK = 1; (vi as any).LEAK = 1
})

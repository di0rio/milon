// What `import … from 'vitest'` gives in a test file.
import { hooks } from './expect.mjs'
import { getCurrentSuite, getCurrentTest, getSuiteHooks, getTestFn, api } from './runner.mjs'

export { assert, chai, createExpect, globalExpect as expect, should } from './expect.mjs'
export { onTestFailed, onTestFinished, recordArtifact } from './runner.mjs'
export { Snapshots } from './snapshot.mjs'
export { vi, vi as vitest } from './vi.mjs'
export const { afterAll, afterEach, aroundAll, aroundEach, beforeAll, beforeEach, describe, it, suite, test } = api

export const assertType = () => {}

/** Types are checked by TypeScript, so at run time every chain of calls is fine. */
export const expectTypeOf = () => anything
const anything = new Proxy(() => {}, { get: (_, key) => (key === 'then' ? undefined : anything), apply: () => anything })

let provided = {}
export const provide = values => (provided = values)
export const inject = key => provided[key]

/** Only the module runner of Vite can use one. */
export class EvaluatedModules {
  constructor() {
    hooks.unfit('EvaluatedModules')
  }
}

export class TestRunner {
  static getCurrentSuite = getCurrentSuite
  static getCurrentTest = getCurrentTest
  static getSuiteHooks = getSuiteHooks
  static getTestFn = getTestFn
}

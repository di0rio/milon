// `test.extend`: values that a test asks for by the names in its first argument.

import { hooks } from './expect.mjs'

const BUILT_IN = ['task', 'signal', 'onTestFailed', 'onTestFinished', 'skip', 'annotate', 'bench', 'expect']
const SCOPES = ['test', 'file', 'worker']
const OPTIONS = ['auto', 'injected', 'scope']

const problem = (name, message) => Object.assign(new Error(message), { name })
const dependency = message => problem('FixtureDependencyError', message)
const isOptions = value => value !== null && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).some(key => OPTIONS.includes(key))
/** Shows the place of the test or hook in an error about it. */
function from(error, origin) {
  if (origin?.stack) error.stack = [`${error.name}: ${error.message}`, ...origin.stack.split('\n    at ').slice(1)].join('\n    at ')
  return error
}

// ---- What a function asks for --------------------------------------------------------------

/** Splits at the commas that are not inside brackets. */
function split(text) {
  const parts = []
  let depth = 0
  let start = 0
  for (let at = 0; at <= text.length; at++) {
    if ('{['.includes(text[at] || ' ')) depth++
    else if ('}]'.includes(text[at] || ' ')) depth--
    else if (at === text.length || (depth === 0 && text[at] === ',')) {
      const part = text.slice(start, at).trim()
      if (part) parts.push(part)
      start = at + 1
    }
  }
  return parts
}

const withoutComments = text => text.replace(/("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (_, string) => string ?? '')
const ORDER = ['1st', '2nd']
const asked = new WeakMap()

/** The names in `({ a, b }) => ...`. `for` and `around` hooks have them in the second argument. */
function namesIn(run, origin) {
  const known = asked.get(run)
  if (known) return known
  // `for` wraps a function that takes the case first, and an `around` hook takes `runTest` first.
  const { fixturesOf: written = run, position = 0 } = run
  const text = withoutComments(String(written))
  const argument = split(text.match(/[^(]*\(([^)]*)/)?.[1] ?? '')[position]
  let names = new Set()
  if (argument) {
    if (!argument.startsWith('{') || !argument.endsWith('}')) {
      throw from(problem('FixtureParseError', `The ${ORDER[position]} argument inside a fixture must use object destructuring pattern, e.g. ({ task } => {}). Instead, received "${argument}".`), origin)
    }
    const parts = split(argument.slice(1, -1).replace(/\s/g, '')).map(part => part.replace(/[:=].*/, ''))
    if (parts.at(-1)?.startsWith('...')) throw from(problem('FixtureParseError', `Rest parameters are not supported in fixtures, received "${parts.at(-1)}".`), origin)
    names = new Set(parts)
  }
  asked.set(run, names)
  return names
}

// ---- Ending them ---------------------------------------------------------------------------

/** What has to end, for each test, file and worker. */
const endings = new WeakMap()
const endingsOf = owner => {
  if (!endings.has(owner)) endings.set(owner, [])
  return endings.get(owner)
}

async function end(list) {
  const errors = []
  for (const ending of list.reverse()) await Promise.resolve().then(ending).catch(error => errors.push(error))
  if (errors.length === 1) throw errors[0]
  if (errors.length > 1) throw new AggregateError(errors, 'Multiple fixture teardowns failed.')
}

export const cleanUp = owner => end(endingsOf(owner).splice(0))
/** Only the ones that started after `mark`. The others belong to the `aroundEach` hooks. */
export const cleanUpFrom = (owner, mark) => end(endingsOf(owner).splice(mark))
cleanUpFrom.mark = owner => endingsOf(owner).length

// ---- Definitions ---------------------------------------------------------------------------

const WORKER = {}
/** Values with the scope of a file or a worker, by that and by fixture. */
let shared = new Map()

const valuesOf = owner => {
  if (!shared.has(owner)) shared.set(owner, new Map())
  return shared.get(owner)
}

/** `extend('name', options, fn)` returns the value, and `extend({ name })` calls `use`. */
function fromBuilder(first, second, third) {
  if (typeof first !== 'string') return first
  const hasOptions = third !== undefined || isOptions(second)
  const options = hasOptions ? second : undefined
  let value = third !== undefined ? third : hasOptions ? {} : second
  if (typeof value === 'function') {
    const build = value
    value = async (context, use) => {
      let ending
      const onCleanup = run => {
        if (ending) throw new Error('onCleanup can only be called once per fixture. Define separate fixtures if you need multiple cleanup functions.')
        ending = run
      }
      await use(await build(context, { onCleanup }))
      await ending?.()
    }
    asked.set(value, namesIn(build))
  }
  return { [first]: options ? [value, options] : value }
}

export class Fixtures {
  /** Changes made with `override` inside a `describe`. */
  overrides = new WeakMap()

  constructor(all = new Map()) {
    this.all = all
  }

  extend(scope, ...args) {
    return new Fixtures(this.read(scope, fromBuilder(...args), this.all))
  }

  override(scope, ...args) {
    if (scope.isTop) this.all = this.read(scope, fromBuilder(...args), this.all)
    else this.overrides.set(scope.suite, this.read(scope, fromBuilder(...args), this.of(scope.suite)))
  }

  of(suite) {
    for (let it = suite; it; it = it.suite) if (this.overrides.has(it)) return this.overrides.get(it)
    return this.all
  }

  read({ isTop, inject }, added, before) {
    const all = new Map(before)
    const errors = []
    for (const [name, entry] of Object.entries(added)) {
      const parent = before.get(name)
      const written = Array.isArray(entry) && entry.length >= 2 && isOptions(entry[1]) ? entry[1] : undefined
      const { auto = false, scope = 'test', injected = false } = written ?? parent ?? {}
      let value = written ? entry[0] : entry
      if (written?.injected) value = inject(name) ?? value
      if (parent && written) {
        if (parent.scope !== scope) errors.push(dependency(`The "${name}" fixture was already registered with a "${scope}" scope.`))
        if (parent.auto !== auto) errors.push(dependency(`The "${name}" fixture was already registered as { auto: ${auto} }.`))
      }
      if (!SCOPES.includes(scope)) errors.push(dependency(`The "${name}" fixture has unknown scope "${scope}".`))
      if (!isTop && scope !== 'test') {
        errors.push(dependency(`The "${name}" fixture cannot be defined with a ${scope} scope${!written?.scope && parent ? ' (inherited from the base fixture)' : ''} inside the describe block. Define it at the top level of the file instead.`))
      }
      const needs = typeof value === 'function' ? namesIn(value) : new Set()
      all.set(name, { name, value, auto, scope, injected, needs, parent, origin: new Error('fixture') })
    }
    for (const fixture of all.values()) {
      for (const need of fixture.needs) {
        if (BUILT_IN.includes(need)) continue
        const other = all.get(need)
        if (!other) errors.push(dependency(`The "${fixture.name}" fixture depends on unknown fixture "${need}".`))
        else if (need === fixture.name && !fixture.parent) errors.push(dependency(`The "${fixture.name}" fixture depends on itself, but does not have a base implementation.`))
        else if (SCOPES.indexOf(fixture.scope) > SCOPES.indexOf(other.scope)) {
          errors.push(dependency(`The ${fixture.scope} "${fixture.name}" fixture cannot depend on a ${other.scope} fixture "${other.name}".`))
        }
      }
    }
    if (errors.length === 1) throw errors[0]
    if (errors.length > 1) throw new AggregateError(errors, 'Cannot resolve user fixtures. See errors for more information.')
    return all
  }

  static async cleanUpFile(file) {
    shared.delete(file)
    await cleanUp(file)
  }

  /** Vitest ends them with the process. milon keeps the process, so they end with the file. */
  static async cleanUpWorker() {
    shared = new Map()
    await cleanUp(WORKER)
  }
}

// ---- Using them ----------------------------------------------------------------------------

/** Everything that `wanted` needs, in the order to start them. */
function inOrder(wanted, all, above = [], found = []) {
  for (let fixture of wanted) {
    if (found.includes(fixture)) continue
    if (above.includes(fixture)) {
      if (!fixture.parent) throw new Error(`Circular fixture dependency detected: ${fixture.name} <- ${[...above].reverse().map(it => it.name).join(' <- ')}`)
      fixture = fixture.parent
    }
    // A fixture that asks for its own name gets the one it replaces.
    const needs = [...fixture.needs].map(name => (name === fixture.name ? fixture.parent : all.get(name))).filter(Boolean)
    inOrder(needs, all, [...above, fixture], found)
    if (!found.includes(fixture)) found.push(fixture)
  }
  return found
}

/** Starts a fixture. It stops at `use(value)`, and goes on when its owner ends. */
function start(fixture, context, owner) {
  if (typeof fixture.value !== 'function') return fixture.value
  const ready = Promise.withResolvers()
  let used = false
  const running = (async () => {
    await fixture.value(context, async value => {
      used = true
      const over = Promise.withResolvers()
      endingsOf(owner).push(() => {
        over.resolve()
        return running
      })
      ready.resolve(value)
      await over.promise
    })
    if (used) return
    throw from(new Error(`Fixture "${fixture.name}" returned without calling "use". Make sure to call "use" in every code path of the fixture function.`), fixture.origin)
  })()
  running.catch(ready.reject)
  return ready.promise
}

function sharedValue(fixture, file) {
  const owner = fixture.scope === 'worker' ? WORKER : file
  const values = valuesOf(owner)
  // Kept as a promise, because tests that run together ask at the same time.
  if (!values.has(fixture)) {
    const context = {}
    for (const from of fixture.scope === 'worker' ? [WORKER] : [WORKER, file]) for (const [it, value] of valuesOf(from)) context[it.name] = value
    const value = (async () => {
      for (const name in context) context[name] = await context[name]
      return start(fixture, context, owner)
    })()
    values.set(fixture, value)
    // The next test, or the next try, starts it again. Before Vitest 5 it stayed failed.
    value.catch(() => hooks.major >= 5 && values.delete(fixture))
  }
  return values.get(fixture)
}

const opened = new WeakMap()
/** Says which fixtures a test can use, with the ones that already run. */
export const openFixtures = (context, fixtures) => opened.set(context, { fixtures: fixtures ?? new Fixtures(), values: new Map() })

const INSTEAD = { aroundAll: 'aroundEach', beforeAll: 'beforeEach', afterAll: 'afterEach' }

/**
 * Makes a function that starts what `run` asks for, and then calls it. Hooks of a suite have no
 * test, so they only get fixtures of the file, and only from `test.beforeAll` and the like.
 */
export function withFixtures(run, { context: own, suite, fixtures: given, suiteHook, origin }) {
  return async context => {
    if (suiteHook) {
      if (!given) {
        const names = namesIn(run, origin)
        if (names.size > 0) {
          throw from(problem('FixtureAccessError', `The ${suiteHook} hook uses fixtures "${[...names].join('", "')}", but has no access to context. Did you forget to call it as "test.${suiteHook}()" instead of "${suiteHook}()"?`), origin)
        }
        return run({})
      }
      context = {}
    }
    context ??= own
    const { fixtures, values } = opened.get(context) ?? { fixtures: given, values: new Map() }
    // A hook gets what `override` changed for the test, also when it is written further out.
    const all = fixtures.of(suiteHook ? suite : (context.task?.suite ?? suite))
    if (all.size === 0) return run(context)
    const names = namesIn(run, origin)
    const wanted = [...all.values()].filter(it => names.has(it.name) || (it.auto && !(suiteHook && it.scope === 'test')))
    const needed = inOrder(wanted, all)
    const tests = suiteHook ? needed.filter(it => it.scope === 'test') : []
    if (tests.length > 0) {
      const list = tests.map(it => `"${it.name}"`).join(', ')
      throw from(
        dependency(
          `Test-scoped fixtures cannot be used inside ${suiteHook} hook. The following fixtures are test-scoped: ${list}. Use { scope: 'file' } or { scope: 'worker' } fixtures instead, or move the logic to ${INSTEAD[suiteHook]} hook.`,
        ),
        origin,
      )
    }
    for (const fixture of needed) {
      if (fixture.scope !== 'test') context[fixture.name] = await sharedValue(fixture, suite.file)
      else if (!values.has(fixture)) {
        // Set first, so that a hook that runs at the same time does not start it again.
        values.set(fixture, true)
        try {
          context[fixture.name] = await start(fixture, context, context)
        } catch (error) {
          values.delete(fixture)
          throw error
        }
        endingsOf(context).push(() => values.delete(fixture))
      }
    }
    return run(context)
  }
}

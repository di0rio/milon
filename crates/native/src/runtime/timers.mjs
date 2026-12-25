// milon's fake timers, with the behaviour of the `vi` methods that change time.

import { syncBuiltinESMExports } from 'node:module'
import nodeTimers from 'node:timers'
import nodeTimersPromises from 'node:timers/promises'
import { promisify } from 'node:util'

// Fake ids start here, so that they never look like the ids of real timers.
const firstId = 1e12
const maxDelay = 2 ** 31 - 1
const notFaked = 'A function to advance timers was called but the timers APIs are not mocked. Call `vi.useFakeTimers()` in the test file first.'
// Node.js uses these inside, so they are only faked on request.
const internal = ['nextTick', 'queueMicrotask']

export class FakeTimers {
  #global
  #natives
  #config
  #childProcess
  #clock
  #fakingTime = false
  #fakingDate = null

  // The constructor runs before the tests, so these are the real functions.
  constructor({ global = globalThis, config, childProcess = !!global.process?.send }) {
    this.#global = global
    this.#config = config
    this.#childProcess = childProcess
    this.#natives = readNatives(global)
  }

  configure(config) {
    this.#config = config
  }

  isFakeTimers() {
    return this.#fakingTime
  }

  useFakeTimers(options) {
    if (options) this.configure({ ...this.#config, ...options })
    const config = this.#config || {}
    const child = this.#childProcess
    if (child && config.toFake?.includes('nextTick')) {
      throw new Error('vi.useFakeTimers({ toFake: ["nextTick"] }) is not supported in node:child_process. Use --pool=threads if mocking nextTick is required.')
    }

    const now = this.#fakingDate || this.#global.Date.now()
    this.useRealTimers()

    let { toFake, toNotFake } = config
    if (toFake === undefined && toNotFake === undefined) {
      toFake = Object.keys(this.#natives.present).filter((name) => !internal.includes(name))
    } else if (toFake === undefined) {
      toNotFake = [...new Set([...toNotFake, ...internal])]
    } else if (child && toNotFake && !toNotFake.includes('nextTick')) {
      toNotFake = [...toNotFake, 'nextTick']
    }
    this.#clock = new Clock(this.#global, this.#natives, {
      now,
      ...config,
      ...(toFake && { toFake }),
      ...(toNotFake && { toNotFake }),
    })
    this.#fakingTime = true
  }

  useRealTimers() {
    if (this.#fakingTime || this.#fakingDate) this.#clock.uninstall()
    this.#fakingTime = false
    this.#fakingDate = null
  }

  setSystemTime(time) {
    // Temporal values say their moment in `epochMilliseconds`.
    const moment = time && typeof time === 'object' && 'epochMilliseconds' in time ? time.epochMilliseconds : time
    const Date = this.#global.Date
    const date = moment === undefined || moment instanceof Date ? moment : new Date(moment)
    if (this.#fakingTime) {
      this.#clock.setSystemTime(date)
      return
    }
    // Without fake timers only the date changes, and it stands still.
    const next = date ?? new Date(this.getRealSystemTime())
    if (this.#fakingDate) this.#clock.setSystemTime(next)
    else this.#clock = new Clock(this.#global, this.#natives, { now: next, toFake: ['Date', 'Temporal'] })
    this.#fakingDate = next
  }

  getMockedSystemTime() {
    return this.#fakingTime ? new this.#global.Date(this.#clock.now) : this.#fakingDate
  }

  getRealSystemTime() {
    return this.#natives.now()
  }

  clearAllTimers() {
    if (this.#fakingTime) this.#clock.reset()
  }

  getTimerCount() {
    return this.#faked().count()
  }

  runAllTimers() {
    this.#faked().runAll()
  }

  async runAllTimersAsync() {
    await this.#faked().runAllAsync()
  }

  runOnlyPendingTimers() {
    this.#faked().runToLast()
  }

  async runOnlyPendingTimersAsync() {
    await this.#faked().runToLastAsync()
  }

  runAllTicks() {
    this.#faked().runJobs()
  }

  advanceTimersByTime(time) {
    this.#faked().tick(time)
  }

  async advanceTimersByTimeAsync(time) {
    await this.#faked().tickAsync(time)
  }

  advanceTimersToNextTimer(steps = 1) {
    const clock = this.#faked()
    for (let i = steps; i > 0; i--) {
      clock.next()
      // Runs the other timers of the same moment.
      clock.tick(0)
      if (clock.count() === 0) break
    }
  }

  async advanceTimersToNextTimerAsync(steps = 1) {
    const clock = this.#faked()
    for (let i = steps; i > 0; i--) {
      await clock.nextAsync()
      clock.tick(0)
      if (clock.count() === 0) break
    }
  }

  advanceTimersToNextFrame() {
    const clock = this.#faked()
    clock.tick(clock.timeToFrame())
  }

  setTimerTickMode(mode, interval) {
    const clock = this.#faked()
    if (mode === 'manual') clock.setTickMode('manual')
    else if (mode === 'nextTimerAsync') clock.setTickMode('nextAsync')
    else if (mode === 'interval') clock.setTickMode('interval', interval)
    else throw new Error(`Invalid tick mode: ${mode}`)
  }

  #faked() {
    if (!this.#fakingTime) throw new Error(notFaked)
    return this.#clock
  }
}

// The real functions, and which of them can be faked here.
function readNatives(global) {
  const { process } = global
  const present = {}
  const add = (name, value) => {
    if (value) present[name] = true
  }
  for (const name of ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date', 'setImmediate', 'clearImmediate']) {
    add(name, global[name])
  }
  add('hrtime', typeof process?.hrtime === 'function')
  add('nextTick', typeof process?.nextTick === 'function')
  add('performance', typeof global.performance?.now === 'function')
  add('requestAnimationFrame', typeof global.requestAnimationFrame === 'function')
  add('queueMicrotask', Object.hasOwn(global, 'queueMicrotask'))
  for (const name of ['cancelAnimationFrame', 'requestIdleCallback', 'cancelIdleCallback']) {
    add(name, typeof global[name] === 'function')
  }
  add('Intl', typeof global.Intl === 'object')
  add('Temporal', typeof global.Temporal?.Now === 'object')

  // Node.js gives objects for timers, and DOM environments give numbers.
  const probe = global.setTimeout?.(() => {}, 0)
  global.clearTimeout?.(probe)

  return {
    present,
    returnsObject: typeof probe === 'object',
    Date: global.Date,
    now: global.Date.now,
    Intl: present.Intl ? Object.defineProperties(Object.create(null), Object.getOwnPropertyDescriptors(global.Intl)) : undefined,
    Temporal: global.Temporal,
    Promise: global.Promise,
    MessageChannel: global.MessageChannel,
    later: global.setImmediate || global.setTimeout,
    setInterval: global.setInterval,
    clearInterval: global.clearInterval,
    // Shared by all the clocks of this environment.
    ids: { next: firstId, order: 0, warned: false },
  }
}

// Which timer runs first. Idle callbacks wait for all the others.
function compare(a, b) {
  const idle = (a.type === 'IdleCallback') - (b.type === 'IdleCallback')
  if (idle) return idle
  if (a.callAt < b.callAt) return -1
  if (a.callAt > b.callAt) return 1
  return !!b.immediate - !!a.immediate || a.order - b.order
}

function epoch(value) {
  if (!value) return 0
  if (typeof value === 'number') return value
  if (typeof value.getTime === 'function') return value.getTime()
  if (typeof value.epochMilliseconds === 'number') return value.epochMilliseconds
  throw new TypeError('now should be milliseconds since UNIX epoch')
}

// '01:11:15' is one hour, eleven minutes and fifteen seconds.
function parseTime(text) {
  if (!text) return 0
  const parts = text.split(':')
  if (parts.length > 3 || !/^(\d\d:){0,2}\d\d?$/.test(text)) {
    throw new Error("tick only understands numbers, 'm:s' and 'h:m:s'. Each part must be two digits")
  }
  return parts.reduce((total, part) => {
    if (Number(part) >= 60) throw new Error(`Invalid time ${text}`)
    return total * 60 + Number(part)
  }, 0) * 1000
}

const clearName = (type) => (type === 'IdleCallback' || type === 'AnimationFrame' ? `cancel${type}` : `clear${type}`)
const scheduleName = (type) => (type === 'IdleCallback' || type === 'AnimationFrame' ? `request${type}` : `set${type}`)

// One installation of the fakes, with its own time and timers.
class Clock {
  #global
  #natives
  #config
  #start
  // Timers by id, and the same ones in the order in which they run.
  #timers = new Map()
  #queue = []
  #jobs = []
  #nanos = 0
  // How far `setSystemTime` moved the date, which `performance.now` ignores.
  #moved = [0, 0]
  #duringTick = false
  #mode = { name: 'manual', delta: undefined, turn: 0 }
  #interval
  #restores = []
  #signals = new Map()
  #uninstalled = false

  constructor(global, natives, config) {
    if ('toFake' in config && 'toNotFake' in config) {
      throw new TypeError('config.toFake and config.toNotFake cannot be used together')
    }
    this.#global = global
    this.#natives = natives
    this.#config = config
    this.#start = Math.floor(epoch(config.now))
    this.now = this.#start
    this.loopLimit = config.loopLimit || 1000

    let names = Object.keys(natives.present)
    if ('toFake' in config) names = config.toFake?.length ? config.toFake : names
    else if ('toNotFake' in config) names = names.filter((name) => !config.toNotFake?.includes(name))

    if (config.shouldAdvanceTime === true) this.setTickMode('interval', config.advanceTimeDelta || 20)
    this.#install(names.filter((name) => natives.present[name]))
  }

  // Scheduling.

  #insert(timer) {
    let low = 0
    let high = this.#queue.length
    while (low < high) {
      const middle = (low + high) >> 1
      if (compare(this.#queue[middle], timer) < 0) low = middle + 1
      else high = middle
    }
    this.#queue.splice(low, 0, timer)
    this.#timers.set(timer.id, timer)
  }

  #delete(timer) {
    const index = this.#queue.indexOf(timer)
    if (index >= 0) this.#queue.splice(index, 1)
    this.#timers.delete(timer.id)
  }

  #callAt(timer) {
    // A timer that is added while time runs cannot run in the same moment.
    return this.now + (parseInt(String(timer.delay)) || (this.#duringTick ? 1 : 0))
  }

  #add(timer) {
    if (timer.func === undefined) throw new Error('Callback must be provided to timer calls')
    if (typeof timer.func !== 'function') {
      throw new TypeError(`[ERR_INVALID_CALLBACK]: Callback must be a function. Received ${timer.func} of type ${typeof timer.func}`)
    }
    timer.type ??= timer.immediate ? 'Immediate' : 'Timeout'
    if ('delay' in timer) {
      let delay = typeof timer.delay === 'number' ? timer.delay : parseInt(timer.delay, 10)
      if (!Number.isFinite(delay)) delay = 0
      timer.delay = delay > maxDelay ? 1 : Math.max(0, delay)
    }
    if ('interval' in timer && timer.interval > maxDelay) timer.interval = 1
    // With a timeout, an idle callback is a normal timer.
    if (timer.idle && !timer.delay) timer.type = 'IdleCallback'

    const { ids } = this.#natives
    timer.id = ids.next++
    timer.order = ids.order++
    timer.callAt = this.#callAt(timer)
    this.#insert(timer)
    return this.#natives.returnsObject ? this.#handle(timer) : timer.id
  }

  // What Node.js returns for a timer.
  #handle(timer) {
    const clock = this
    return {
      refed: true,
      ref() {
        this.refed = true
        return this
      },
      unref() {
        this.refed = false
        return this
      },
      hasRef() {
        return this.refed
      },
      refresh() {
        clock.#delete(timer)
        timer.callAt = clock.#callAt(timer)
        timer.order = clock.#natives.ids.order++
        clock.#insert(timer)
        return this
      },
      [Symbol.toPrimitive]() {
        return timer.id
      },
    }
  }

  #clear(handle, type) {
    if (!handle) return
    const id = Number(handle)
    if (Number.isNaN(id) || id < firstId) {
      const name = clearName(type)
      if (this.#config.shouldClearNativeTimers === true) return this.#originals[name]?.call(this.#global, handle)
      if (!this.#natives.ids.warned) {
        this.#natives.ids.warned = true
        console.warn(`FakeTimers: ${name} was invoked to clear a native timer instead of one created by this library.\nTo automatically clean-up native timers, use \`shouldClearNativeTimers\`.`)
      }
    }
    const timer = this.#timers.get(id)
    if (!timer) return
    const interchangeable = ['Timeout', 'Interval']
    if (timer.type !== type && !(interchangeable.includes(timer.type) && interchangeable.includes(type))) {
      throw new Error(`Cannot clear timer: timer created with ${scheduleName(timer.type)}() but cleared with ${clearName(type)}()`)
    }
    this.#delete(timer)
  }

  // Running.

  #call(timer) {
    this.#delete(timer)
    if (typeof timer.interval === 'number') {
      timer.callAt += timer.interval
      timer.order = this.#natives.ids.order++
      this.#insert(timer)
    }
    timer.func.apply(null, typeof timer.args === 'function' ? timer.args() : timer.args)
  }

  count() {
    return this.#queue.length + this.#jobs.length
  }

  // `nextTick` and `queueMicrotask` callbacks, including the ones they add.
  runJobs() {
    for (let i = 0; i < this.#jobs.length; i++) {
      const { func, args } = this.#jobs[i]
      func.apply(null, args)
      if (i > this.loopLimit) throw this.#loopError()
    }
    this.#jobs = []
  }

  #loopError() {
    return new Error(`Aborting after running ${this.loopLimit} timers, assuming an infinite loop!`)
  }

  #toMs(time) {
    if (typeof time === 'number') return time
    const { Temporal } = this.#natives
    if (Temporal && typeof time?.total === 'function') {
      const relativeTo = Temporal.Instant.fromEpochMilliseconds(this.now).toZonedDateTimeISO(Temporal.Now.timeZoneId())
      return time.total({ unit: 'millisecond', relativeTo })
    }
    return parseTime(time)
  }

  #firstBetween(from, to) {
    // A lone idle callback runs even before its time.
    if (this.#queue.length === 1 && this.#queue[0].idle) return this.#queue[0]
    return this.#queue.find((timer) => timer.callAt >= from && timer.callAt <= to)
  }

  // Moves time forward. It stops after each timer, so that the async form can
  // let promises settle there.
  *#ticking(time) {
    const exact = this.#toMs(time)
    if (exact < 0) throw new TypeError('Negative ticks are not supported')
    let nanos = this.#nanos + Math.floor((exact * 1e6) % 1e6)
    let from = this.now
    let to = from + Math.floor(exact)
    if (nanos >= 1e6) {
      to += 1
      nanos -= 1e6
    }
    this.#nanos = nanos
    this.#duringTick = true

    // A callback can call `setSystemTime`, and the range moves with it.
    let before = this.now
    let previous = from
    const follow = () => {
      from += this.now - before
      to += this.now - before
      previous += this.now - before
    }
    this.runJobs()
    follow()
    previous = from

    let failed = false
    let error
    let timer = this.#firstBetween(from, to)
    while (timer && from <= to) {
      if (this.#timers.has(timer.id)) {
        from = this.now = before = timer.callAt
        try {
          this.runJobs()
          this.#call(timer)
        } catch (thrown) {
          if (!failed) error = thrown
          failed = true
        }
        yield
        follow()
      }
      timer = this.#firstBetween(previous, to)
      previous = from
    }
    before = this.now
    this.runJobs()
    follow()
    this.#duringTick = false

    // The last jobs can add timers inside the range.
    if (this.#firstBetween(from, to)) {
      try {
        this.tick(to - this.now)
      } catch (thrown) {
        if (!failed) error = thrown
        failed = true
      }
    } else {
      this.now = to
      this.#nanos = nanos
    }
    if (failed) throw error
  }

  tick(time) {
    const steps = this.#ticking(time)
    while (!steps.next().done);
  }

  next() {
    this.runJobs()
    const timer = this.#queue[0]
    if (!timer) return
    this.#duringTick = true
    try {
      this.now = timer.callAt
      this.#call(timer)
      this.runJobs()
    } finally {
      this.#duringTick = false
    }
  }

  runAll() {
    this.runJobs()
    for (let i = 0; i < this.loopLimit; i++) {
      if (this.#queue.length === 0) return
      this.next()
    }
    throw this.#loopError()
  }

  runToLast() {
    const last = this.#queue.at(-1)
    if (last) this.tick(last.callAt - this.now)
    else this.runJobs()
  }

  timeToFrame() {
    return 16 - ((this.now - this.#start) % 16)
  }

  // A turn of the real event loop, which lets all promises settle.
  #turn() {
    const { Promise, later } = this.#natives
    return new Promise((resolve) => later(resolve))
  }

  // Calls `step` in its own turn of the event loop until it answers true. The
  // timers run in that callback, so their ticks and promises keep the order.
  #eachTurn(step) {
    const { Promise, later } = this.#natives
    return new Promise((resolve, reject) => {
      const run = () => {
        try {
          if (step()) resolve()
          else later(run)
        } catch (error) {
          reject(error)
        }
      }
      later(run)
    })
  }

  // Automatic ticking waits while a manual async method runs.
  async #alone(step) {
    const paused = this.#mode.name === 'nextAsync'
    if (paused) this.setTickMode('manual')
    try {
      await this.#eachTurn(step)
    } finally {
      if (paused && !this.#uninstalled) this.setTickMode('nextAsync')
    }
  }

  tickAsync(time) {
    const steps = this.#ticking(time)
    return this.#alone(() => steps.next().done)
  }

  nextAsync() {
    let fired = false
    let failed = false
    let error
    return this.#alone(() => {
      const timer = !fired && this.#queue[0]
      if (!timer) {
        if (failed) throw error
        return true
      }
      fired = true
      this.#duringTick = true
      this.now = timer.callAt
      try {
        this.#call(timer)
      } catch (thrown) {
        failed = true
        error = thrown
      }
      this.#duringTick = false
      return false
    })
  }

  runAllAsync() {
    let runs = 0
    return this.#alone(() => {
      this.runJobs()
      if (runs++ >= this.loopLimit) throw this.#loopError()
      if (this.#queue.length === 0) return true
      this.next()
      return false
    })
  }

  runToLastAsync() {
    let steps
    return this.#alone(() => {
      if (steps) return steps.next().done
      const last = this.#queue.at(-1)
      if (!last) {
        this.runJobs()
        return true
      }
      steps = this.#ticking(last.callAt - this.now)
      return false
    })
  }

  setTickMode(name, delta) {
    if (name === this.#mode.name && delta === this.#mode.delta) return
    if (this.#mode.name === 'interval') this.#natives.clearInterval.call(this.#global, this.#interval)
    this.#mode = { name, delta, turn: this.#mode.turn + 1 }
    if (name === 'interval') {
      const every = delta || 20
      this.#interval = this.#natives.setInterval.call(this.#global, () => this.tick(every), every)
    } else if (name === 'nextAsync') {
      this.#runUntilModeChanges(this.#mode.turn)
    }
  }

  async #runUntilModeChanges(turn) {
    const { Promise, MessageChannel } = this.#natives
    while (this.#mode.turn === turn) {
      // Unlike a timeout, a message has no minimum delay.
      const channel = new MessageChannel()
      await new Promise((resolve) => {
        channel.port1.onmessage = resolve
        channel.port2.postMessage(undefined)
      })
      channel.port1.close()
      channel.port2.close()
      await this.#turn()
      if (this.#mode.turn !== turn) return
      this.next()
    }
  }

  reset() {
    this.#nanos = 0
    this.#timers = new Map()
    this.#queue = []
    this.#jobs = []
    this.now = this.#start
  }

  setSystemTime(time) {
    const now = epoch(time)
    const difference = now - this.now
    this.#moved[0] += difference
    this.#moved[1] += this.#nanos
    this.now = now
    this.#nanos = 0
    // Timers keep the time that they still have to wait.
    for (const timer of this.#queue) timer.callAt += difference
  }

  // Fakes.

  #hrtime(previous) {
    const passed = this.now - this.#moved[0] - this.#start
    const seconds = Math.floor(passed / 1000)
    const nanos = (passed - seconds * 1000) * 1e6 + this.#nanos - this.#moved[1]
    if (!Array.isArray(previous)) return [seconds, nanos]
    if (previous[1] > 1e9) throw new TypeError("Number of nanoseconds can't exceed a billion")
    const difference = nanos - previous[1]
    return difference < 0
      ? [seconds - previous[0] - 1, difference + 1e9]
      : [seconds - previous[0], difference]
  }

  #performanceNow() {
    const [seconds, nanos] = this.#hrtime()
    return seconds * 1000 + nanos / 1e6
  }

  #fake(name) {
    const clock = this
    const timer = (properties) => clock.#add(properties)
    switch (name) {
      case 'setTimeout': {
        function setTimeout(func, timeout) {
          return timer({ func, args: Array.prototype.slice.call(arguments, 2), delay: timeout })
        }
        setTimeout[promisify.custom] = (delay, value) =>
          new clock.#global.Promise((resolve) => timer({ func: resolve, args: [value], delay }))
        return setTimeout
      }
      case 'setInterval':
        return function setInterval(func, timeout) {
          const delay = parseInt(String(timeout), 10)
          return timer({ func, args: Array.prototype.slice.call(arguments, 2), delay, interval: delay, type: 'Interval' })
        }
      case 'setImmediate': {
        function setImmediate(func) {
          return timer({ func, args: Array.prototype.slice.call(arguments, 1), immediate: true })
        }
        setImmediate[promisify.custom] = (value) =>
          new clock.#global.Promise((resolve) => timer({ func: resolve, args: [value], immediate: true }))
        return setImmediate
      }
      case 'clearTimeout':
        return function clearTimeout(id) {
          return clock.#clear(id, 'Timeout')
        }
      case 'clearInterval':
        return function clearInterval(id) {
          return clock.#clear(id, 'Interval')
        }
      case 'clearImmediate':
        return function clearImmediate(id) {
          return clock.#clear(id, 'Immediate')
        }
      case 'nextTick':
        return function nextTick(func) {
          clock.#jobs.push({ func, args: Array.prototype.slice.call(arguments, 1) })
        }
      case 'queueMicrotask':
        return function queueMicrotask(func) {
          clock.#jobs.push({ func, args: [] })
        }
      case 'requestAnimationFrame':
        return function requestAnimationFrame(func) {
          return Number(timer({ func, delay: clock.timeToFrame(), args: () => [clock.#performanceNow()], type: 'AnimationFrame' }))
        }
      case 'cancelAnimationFrame':
        return function cancelAnimationFrame(id) {
          return clock.#clear(id, 'AnimationFrame')
        }
      case 'requestIdleCallback':
        return function requestIdleCallback(func, { timeout } = {}) {
          const deadline = { didTimeout: true, timeRemaining: () => (clock.count() > 0 ? 50 : 0) }
          return Number(timer({ func, args: [deadline], delay: timeout, idle: true }))
        }
      case 'cancelIdleCallback':
        return function cancelIdleCallback(id) {
          return clock.#clear(id, 'IdleCallback')
        }
      case 'hrtime': {
        const hrtime = (previous) => clock.#hrtime(previous)
        hrtime.bigint = () => {
          const [seconds, nanos] = clock.#hrtime()
          return BigInt(seconds) * 1000000000n + BigInt(nanos)
        }
        return hrtime
      }
      case 'Date':
        return this.#date()
      case 'Intl':
        return this.#intl()
      case 'Temporal':
        return this.#temporal()
      case 'performance':
        return this.#performance()
    }
  }

  #date() {
    const clock = this
    const NativeDate = this.#natives.Date
    class ClockDate extends NativeDate {
      static [Symbol.hasInstance](instance) {
        return instance instanceof NativeDate
      }

      constructor(...args) {
        if (args.length === 0) super(clock.now)
        else super(...args)
        // Code that compares `constructor` still sees a date.
        Object.defineProperty(this, 'constructor', { value: NativeDate, enumerable: false })
      }
    }
    ClockDate.isFake = true
    ClockDate.now = function now() {
      return clock.now
    }
    ClockDate.toString = function toString() {
      return NativeDate.toString()
    }
    // `Date()` without `new` gives the text of the current time.
    return new Proxy(ClockDate, {
      apply: () => new NativeDate(clock.now).toString(),
    })
  }

  // Formatters that use the fake time when they get no date.
  #intl() {
    const clock = this
    const NativeIntl = this.#natives.Intl
    const Intl = { clock }
    for (const name of Object.getOwnPropertyNames(NativeIntl)) Intl[name] = NativeIntl[name]
    Intl.DateTimeFormat = function (...args) {
      const real = new NativeIntl.DateTimeFormat(...args)
      const formatter = {}
      for (const name of ['formatRange', 'formatRangeToParts', 'resolvedOptions']) formatter[name] = real[name].bind(real)
      for (const name of ['format', 'formatToParts']) formatter[name] = (date) => real[name](date || clock.now)
      return formatter
    }
    Intl.DateTimeFormat.prototype = Object.create(NativeIntl.DateTimeFormat.prototype)
    Intl.DateTimeFormat.supportedLocalesOf = NativeIntl.DateTimeFormat.supportedLocalesOf
    return Intl
  }

  #temporal() {
    const Native = this.#natives.Temporal
    const zone = () => Native.Now.timeZoneId()
    const instant = () => Native.Instant.fromEpochNanoseconds(BigInt(this.now) * 1000000n + BigInt(this.#nanos))
    const zoned = (timeZone) => instant().toZonedDateTimeISO(timeZone ?? zone())
    const Now = {
      instant,
      timeZoneId: zone,
      zonedDateTimeISO: zoned,
      plainDateTimeISO: (timeZone) => zoned(timeZone).toPlainDateTime(),
      plainDateISO: (timeZone) => zoned(timeZone).toPlainDate(),
      plainTimeISO: (timeZone) => zoned(timeZone).toPlainTime(),
    }
    const Temporal = Object.create(Object.getPrototypeOf(Native), Object.getOwnPropertyDescriptors(Native))
    Object.defineProperty(Temporal, 'Now', { value: Now, writable: true, enumerable: false, configurable: true })
    return Temporal
  }

  #performance() {
    const clock = this
    const fake = Object.create(null)
    fake.now = () => clock.#performanceNow()
    const prototype = this.#global.performance.constructor?.prototype ?? this.#global.Performance?.prototype
    if (!prototype) return fake

    for (const name of Object.getOwnPropertyNames(prototype)) {
      if (name !== 'now') fake[name] = name.startsWith('getEntries') ? () => [] : () => {}
    }
    class FakePerformanceEntry {
      constructor(name, entryType, duration) {
        this.name = name
        this.entryType = entryType
        this.startTime = 0
        this.duration = duration
      }

      toJSON() {
        return JSON.stringify({ ...this })
      }
    }
    fake.mark = (name) => new FakePerformanceEntry(name, 'mark', 0)
    fake.measure = (name) => new FakePerformanceEntry(name, 'measure', 100)
    fake.timeOrigin = epoch(this.#config.now)
    return fake
  }

  // Installing.

  #originals = {}

  #replace(target, name, value) {
    const descriptor = Object.getOwnPropertyDescriptor(target, name)
    const previous = target[name]
    if (descriptor?.get && !descriptor.set) {
      Object.defineProperty(target, name, { value, writable: true, configurable: true, enumerable: descriptor.enumerable })
    } else {
      target[name] = value
    }
    this.#restores.push(() => {
      if (!descriptor) {
        delete target[name]
        return
      }
      Object.defineProperty(target, name, descriptor)
      // Node.js keeps the value of an accessor such as `performance` inside.
      if (descriptor.set) target[name] = previous
    })
  }

  #install(names) {
    for (const name of names) {
      const inProcess = name === 'hrtime' || name === 'nextTick'
      const target = inProcess ? this.#global.process : this.#global
      const fake = this.#fake(name)
      // Testing libraries look for `clock` to know that timers are fake.
      fake.clock = this
      this.#originals[name] = target[name]
      this.#replace(target, name, fake)
    }
    if (this.#config.fakeNodeBuiltins && this.#global === globalThis) this.#installModules(names)
  }

  // The `timers` and `timers/promises` modules of Node.js.
  #installModules(names) {
    for (const name of names) {
      if (nodeTimers[name]) this.#replace(nodeTimers, name, this.#global[name])
    }
    if (names.includes('setTimeout')) {
      this.#replace(nodeTimersPromises, 'setTimeout', (delay, value, options) =>
        this.#promise('setTimeout', 'clearTimeout', delay, value, options))
    }
    if (names.includes('setImmediate')) {
      this.#replace(nodeTimersPromises, 'setImmediate', (value, options) =>
        this.#promise('setImmediate', 'clearImmediate', undefined, value, options))
    }
    if (names.includes('setInterval')) {
      this.#replace(nodeTimersPromises, 'setInterval', (delay, value, options = {}) => ({
        [Symbol.asyncIterator]: () => this.#iterator(delay, value, options.signal),
      }))
    }
    // Keeps the named exports of the modules up to date.
    this.#restores.push(syncBuiltinESMExports)
    syncBuiltinESMExports()
  }

  #onAbort(signal, listener) {
    signal.addEventListener('abort', listener)
    this.#signals.set(listener, signal)
  }

  #forget(listener) {
    this.#signals.get(listener)?.removeEventListener('abort', listener)
    this.#signals.delete(listener)
  }

  #promise(set, clear, delay, value, { signal } = {}) {
    return new this.#global.Promise((resolve, reject) => {
      let handle
      const abort = () => {
        this.#forget(abort)
        this.#fake(clear)(handle)
        reject(signal.reason)
      }
      const done = () => {
        this.#forget(abort)
        resolve(value)
      }
      handle = set === 'setTimeout' ? this.#fake(set)(done, delay) : this.#fake(set)(done)
      if (signal?.aborted) abort()
      else if (signal) this.#onAbort(signal, abort)
    })
  }

  // `for await` over `setInterval` of `timers/promises`.
  #iterator(delay, value, signal) {
    const waiting = []
    let ready = 0
    let done = !!signal?.aborted
    let thrown = false
    let returning
    const handle = this.#fake('setInterval')(() => {
      if (waiting.length) waiting.shift()()
      else ready++
    }, delay)
    const abort = () => {
      this.#forget(abort)
      this.#fake('clearInterval')(handle)
      done = true
      for (const resolve of waiting) resolve()
    }
    if (signal && !signal.aborted) this.#onAbort(signal, abort)
    const throwIfAborted = () => {
      if (!signal?.aborted || thrown) return
      thrown = true
      throw signal.reason
    }
    const end = { done: true, value: undefined }
    return {
      next: async () => {
        throwIfAborted()
        if (done) return end
        if (ready > 0) {
          ready--
          return { done: false, value }
        }
        await new this.#global.Promise((resolve) => waiting.push(resolve))
        if (returning && waiting.length === 0) returning()
        throwIfAborted()
        return done ? end : { done: false, value }
      },
      return: async () => {
        if (done) return end
        if (waiting.length) await new this.#global.Promise((resolve) => (returning = resolve))
        this.#fake('clearInterval')(handle)
        this.#forget(abort)
        done = true
        return end
      },
    }
  }

  uninstall() {
    this.#uninstalled = true
    this.setTickMode('manual')
    for (const restore of this.#restores.splice(0).reverse()) restore()
    for (const listener of [...this.#signals.keys()]) this.#forget(listener)
  }
}

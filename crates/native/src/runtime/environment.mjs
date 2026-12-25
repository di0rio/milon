// Puts the names of a browser on `globalThis`, from jsdom, happy-dom or the edge runtime.
import { URL as NodeURL } from 'node:url'

/** Node has these too, and tests of a page mean the ones of the page. */
const FROM_PAGE =
  'DOMException EventTarget Event CloseEvent CustomEvent ErrorEvent MessageEvent StorageEvent ProgressEvent Crypto Performance Navigator navigator FormData Blob File WebSocket Storage localStorage sessionStorage Uint8Array Uint16Array Uint32Array Uint8ClampedArray Int8Array Int16Array Int32Array Float32Array Float64Array ArrayBuffer'.split(' ')
const FROM_HAPPY_DOM = 'Request Response MessagePort fetch Headers AbortController AbortSignal URL URLSearchParams FormData'.split(' ')
/** jsdom has these on a prototype. */
const INHERITED = ['addEventListener', 'removeEventListener', 'dispatchEvent']
const ITSELF = ['window', 'self', 'top', 'parent']

/** Returns how to take the names away again. */
export function populateGlobal(global, window, { bindFunctions = false, additionalKeys = [] } = {}) {
  const wanted = new Set([...FROM_PAGE, ...additionalKeys])
  const names = [...new Set([...wanted, ...INHERITED, ...Object.getOwnPropertyNames(window)])].filter(name => !ITSELF.includes(name) && name in window && (!(name in global) || wanted.has(name)))
  const originals = new Map()
  for (const name of names) {
    // Reading the value of `localStorage` in Node prints a warning.
    if (name in global) originals.set(name, Object.getOwnPropertyDescriptor(global, name) ?? { value: global[name], configurable: true, writable: true, enumerable: true })
    const isMethod = bindFunctions && typeof window[name] === 'function' && name[0] !== name[0].toUpperCase()
    const bound = isMethod ? window[name].bind(window) : undefined
    let own
    Object.defineProperty(global, name, {
      configurable: true,
      get: () => (own ? own.value : (bound ?? window[name])),
      set(value) {
        own = { value }
        // `innerWidth` decides what `matchMedia` says.
        window[name] = value
      },
    })
  }
  for (const name of ITSELF) global[name] = global
  if (global.document?.defaultView) Object.defineProperty(global.document, 'defaultView', { configurable: true, enumerable: true, get: () => global })
  const keys = new Set([...names, ...ITSELF])
  const restore = () => {
    for (const name of keys) delete global[name]
    for (const [name, descriptor] of originals) Object.defineProperty(global, name, descriptor)
  }
  return { keys, originals, restore }
}

/** An error in a listener of the page fails the run, unless the test listens to errors. */
function reportErrors(window) {
  let own = 0
  const report = event => {
    if (own > 0 || event.error == null) return
    event.preventDefault()
    process.emit('uncaughtException', event.error)
  }
  const add = window.addEventListener.bind(window)
  const remove = window.removeEventListener.bind(window)
  add('error', report)
  window.addEventListener = (...args) => {
    if (args[0] === 'error') own++
    return add(...args)
  }
  window.removeEventListener = (...args) => {
    if (args[0] === 'error' && own > 0) own--
    return remove(...args)
  }
  return () => remove('error', report)
}

/** jsdom refuses the `AbortSignal` of Node, which stays the global one because of `fetch`. */
function acceptNodeSignals(window) {
  const signals = new WeakMap()
  const { prototype } = window.EventTarget
  const { addEventListener } = prototype
  const translate = signal => {
    if (!signals.has(signal)) {
      const controller = new window.AbortController()
      signal.addEventListener('abort', () => controller.abort(signal.reason))
      signals.set(signal, controller.signal)
    }
    return signals.get(signal)
  }
  prototype.addEventListener = function (type, listener, options) {
    if (options?.signal != null && typeof options === 'object' && !(options.signal instanceof window.AbortSignal)) options = { ...options, signal: translate(options.signal) }
    return addEventListener.call(this, type, listener, options)
  }
}

/** `Request` and `URL` of Node do not know the `Blob` and `FormData` of jsdom. */
function acceptPageValues(global, window, { Request, Blob, FormData }, implementationOf) {
  const toBlob = blob => {
    const inner = implementationOf(blob)
    return new Blob([inner._bytes ?? inner._buffer], { type: blob.type })
  }
  const toForm = form => {
    const copy = new FormData()
    form.forEach((value, key) => copy.append(key, value instanceof window.Blob ? toBlob(value) : value))
    return copy
  }
  global.Request = class extends Request {
    static name = 'Request'
    constructor(input, init) {
      const { body } = init ?? {}
      if (body instanceof window.Blob) init = { ...init, body: toBlob(body) }
      else if (body instanceof window.FormData) init = { ...init, body: toForm(body) }
      super(input, init)
    }
    static [Symbol.hasInstance](value) {
      return value instanceof Request
    }
  }
  global.URL = class extends NodeURL {
    static name = 'URL'
    static createObjectURL(blob) {
      return NodeURL.createObjectURL(blob instanceof window.Blob ? toBlob(blob) : blob)
    }
    static [Symbol.hasInstance](value) {
      return value instanceof NodeURL
    }
  }
}

async function openJsdom(global, { jsdom: options = {} }, load) {
  const kept = { Request: global.Request, Blob: global.Blob, FormData: global.FormData }
  const [request, url] = ['Request', 'URL'].map(name => Object.getOwnPropertyDescriptor(global, name))
  const jsdom = await load('jsdom')
  const {
    html = '<!DOCTYPE html>', userAgent, url: address = 'http://localhost:3000', contentType = 'text/html', pretendToBeVisual = true,
    includeNodeLocations = false, runScripts = 'dangerously', resources, console: withConsole = false, cookieJar = false, ...rest
  } = options
  let virtualConsole
  if (withConsole && global.console) {
    virtualConsole = new jsdom.VirtualConsole()
    // The name changed in jsdom 27.
    if ('sendTo' in virtualConsole) virtualConsole.sendTo(global.console)
    else virtualConsole.forwardTo(global.console)
  }
  const { ResourceLoader } = jsdom
  const loading = ResourceLoader
    ? { resources: resources ?? (userAgent ? new ResourceLoader({ userAgent }) : undefined), userAgent }
    : { resources: userAgent ? { userAgent } : resources }
  const dom = new jsdom.JSDOM(html, {
    pretendToBeVisual, runScripts, url: address, virtualConsole, includeNodeLocations, contentType,
    cookieJar: cookieJar ? new jsdom.CookieJar() : undefined,
    ...loading, ...rest,
  })
  const { window } = dom
  acceptNodeSignals(window)
  const { restore } = populateGlobal(global, window, { bindFunctions: true })
  const stopReporting = reportErrors(global)
  let implementationOf
  acceptPageValues(global, window, kept, blob => {
    // jsdom hides the bytes behind a symbol, and moved the file that knows it.
    implementationOf ??= load('jsdom/lib/generated/idl/utils.js', 'jsdom/lib/jsdom/living/generated/utils.js')?.implForWrapper ?? (it => it[Object.getOwnPropertySymbols(new window.Blob())[0]])
    return implementationOf(blob)
  })
  global.jsdom = dom
  return () => {
    stopReporting()
    window.close()
    delete global.jsdom
    restore()
    Object.defineProperty(global, 'Request', request)
    Object.defineProperty(global, 'URL', url)
  }
}

async function openHappyDom(global, { happyDOM: options = {} }, load) {
  const { Window, GlobalWindow } = await load('happy-dom')
  const window = new (GlobalWindow || Window)({
    ...options,
    console: global.console,
    url: options.url || 'http://localhost:3000',
    settings: { ...options.settings, disableErrorCapturing: true },
  })
  const { restore } = populateGlobal(global, window, { bindFunctions: true, additionalKeys: FROM_HAPPY_DOM })
  return async () => {
    if (window.close && window.happyDOM.abort) {
      await window.happyDOM.abort()
      window.close()
    } else window.happyDOM.cancelAsync()
    restore()
  }
}

async function openEdge(global, _options, load) {
  const { EdgeVM } = await load('@edge-runtime/vm')
  const { context } = new EdgeVM({ extend: context => Object.assign(context, { global: context, Buffer }) })
  return populateGlobal(global, context, { bindFunctions: true }).restore
}

const ENVIRONMENTS = { jsdom: openJsdom, 'happy-dom': openHappyDom, 'edge-runtime': openEdge }

/** Whether code for this environment is code for a browser. */
export const isPage = name => name === 'jsdom' || name === 'happy-dom'

/**
 * Prepares `global` for tests, and returns how to undo it. `load(name)` gives a package, and
 * right away when it was loaded already. A project's own environment comes as an object.
 */
export async function openEnvironment(environment, options, load, global = globalThis) {
  if (environment === 'node') {
    const { Console } = await import('node:console')
    global.console.Console = Console
    return () => delete global.console.Console
  }
  if (typeof environment !== 'string') {
    const opened = await environment.setup(global, options)
    return () => opened?.teardown?.(global)
  }
  return ENVIRONMENTS[environment](global, options, load)
}

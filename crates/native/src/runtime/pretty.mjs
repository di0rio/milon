// The text that snapshots, diffs and messages show for a value. It has to be the
// same as the one of @vitest/pretty-format, or saved snapshots stop matching.

// Read once, so that fake timers and mocks cannot change them.
const toTag = Object.prototype.toString
const toISOString = Date.prototype.toISOString
const errorToString = Error.prototype.toString
const regExpToString = RegExp.prototype.toString
const symbolToString = Symbol.prototype.toString

const ARRAY_TAGS = new Set(['Array', 'ArrayBuffer', 'DataView', 'Float32Array', 'Float64Array', 'Int8Array', 'Int16Array', 'Int32Array', 'Uint8Array', 'Uint8ClampedArray', 'Uint16Array', 'Uint32Array'].map((name) => `[object ${name}]`))

function keysOf(object, compareKeys) {
  const keys = Object.keys(object)
  if (compareKeys !== null) keys.sort(compareKeys)
  for (const symbol of Object.getOwnPropertySymbols(object)) {
    if (Object.getOwnPropertyDescriptor(object, symbol).enumerable) keys.push(symbol)
  }
  return keys
}

// The entries of a collection, one per line. `print` turns an item into text.
function block(items, total, config, indentation, print) {
  let result = ''
  let index = 0
  const inner = indentation + config.indent
  let current = items.next()
  if (current.done) return ''
  while (!current.done) {
    result += inner
    if (index++ === config.maxWidth) {
      result += typeof total === 'number' ? `…(${total - index + 1})` : '…'
      break
    }
    result += print(current.value, inner)
    current = items.next()
    if (!current.done) result += `,${config.spacingInner}`
    else if (!config.min) result += ','
  }
  return config.spacingOuter + result + config.spacingOuter + indentation
}

function entries(iterator, config, indentation, depth, refs, print, separator, total) {
  return block(iterator, total, config, indentation, ([key, value], inner) => print(key, config, inner, depth, refs) + separator + print(value, config, inner, depth, refs))
}

function values(iterator, config, indentation, depth, refs, print, total) {
  return block(iterator, total, config, indentation, (value, inner) => print(value, config, inner, depth, refs))
}

// Not `block`: holes stay empty, and the rest is always counted.
function listItems(list, config, indentation, depth, refs, print) {
  const view = list instanceof ArrayBuffer ? new DataView(list) : list
  const isView = view instanceof DataView
  const length = isView ? view.byteLength : view.length
  if (!(length > 0)) return ''
  const inner = indentation + config.indent
  let result = config.spacingOuter
  for (let index = 0; index < length; index++) {
    result += inner
    if (index === config.maxWidth) {
      result += `…(${length - index})`
      break
    }
    if (isView || index in view) result += print(isView ? view.getInt8(index) : view[index], config, inner, depth, refs)
    if (index < length - 1) result += `,${config.spacingInner}`
    else if (!config.min) result += ','
  }
  return result + config.spacingOuter + indentation
}

function properties(value, config, indentation, depth, refs, print, compareKeys = config.compareKeys) {
  const keys = keysOf(value, compareKeys)
  if (!keys.length) return ''
  const inner = indentation + config.indent
  let result = config.spacingOuter
  for (let index = 0; index < keys.length; index++) {
    result += inner
    if (index === config.maxWidth) {
      result += `…(${keys.length - index})`
      break
    }
    const key = keys[index]
    const bare = !config.quoteKeys && typeof key === 'string' && key !== '__proto__' && /^[a-z_]\w*$/i.test(key)
    const name = bare ? key : print(key, config, inner, depth, refs)
    result += `${name}: ${print(value[key], config, inner, depth, refs)}`
    if (index < keys.length - 1) result += `,${config.spacingInner}`
    else if (!config.min) result += ','
  }
  return result + config.spacingOuter + indentation
}

const asymmetric = Symbol.for('jest.asymmetricMatcher')

const AsymmetricMatcher = {
  test: (value) => value && value.$$typeof === asymmetric,
  serialize(value, config, indentation, depth, refs, print) {
    const name = value.toString()
    if (name === 'ArrayContaining' || name === 'ArrayNotContaining') {
      if (++depth > config.maxDepth) return `[${name}]`
      return `${name} [${listItems(value.sample, config, indentation, depth, refs, print)}]`
    }
    if (name === 'ObjectContaining' || name === 'ObjectNotContaining') {
      if (++depth > config.maxDepth) return `[${name}]`
      return `${name} {${properties(value.sample, config, indentation, depth, refs, print)}}`
    }
    if (['StringMatching', 'StringNotMatching', 'StringContaining', 'StringNotContaining'].includes(name)) {
      return `${name} ${print(value.sample, config, indentation, depth, refs)}`
    }
    if (typeof value.toAsymmetricMatcher !== 'function') throw new TypeError(`Asymmetric matcher ${value.constructor.name} does not implement toAsymmetricMatcher()`)
    return value.toAsymmetricMatcher().replaceAll('\n', `\n${indentation}`)
  },
}

const NAMED_COLLECTIONS = new Set(['DOMStringMap', 'NamedNodeMap'])

const DOMCollection = {
  test: (value) => {
    const name = value && value.constructor && value.constructor.name
    return !!name && (NAMED_COLLECTIONS.has(name) || /^(?:HTML\w*Collection|NodeList)$/.test(name))
  },
  serialize(collection, config, indentation, depth, refs, print) {
    const name = collection.constructor.name
    if (++depth > config.maxDepth) return `[${name}]`
    const prefix = config.min ? '' : `${name} `
    if (!NAMED_COLLECTIONS.has(name)) return `${prefix}[${listItems([...collection], config, indentation, depth, refs, print)}]`
    const object = name === 'NamedNodeMap' ? attributesOf([...collection]) : { ...collection }
    return `${prefix}{${properties(object, config, indentation, depth, refs, print)}}`
  },
}

function attributesOf(attributes) {
  const object = {}
  for (const attribute of attributes) object[attribute.name] = attribute.value
  return object
}

// Markup, shared by the DOM and the React plugins.

const escapeHTML = (text) => text.replaceAll('<', '&lt;').replaceAll('>', '&gt;')

function markupProps(keys, props, config, indentation, depth, refs, print) {
  const inner = indentation + config.indent
  return keys.map((key) => {
    const value = props[key]
    // Values that Vitest hides in elements of its browser mode.
    if (typeof value === 'string' && value.startsWith('__vitest_') && /__vitest_\d+__/.test(value)) return ''
    let printed = print(value, config, inner, depth, refs)
    if (typeof value !== 'string') {
      if (printed.includes('\n')) printed = config.spacingOuter + inner + printed + config.spacingOuter + indentation
      printed = `{${printed}}`
    }
    const { prop, value: color } = config.colors
    return `${config.spacingInner + indentation + prop.open + key + prop.close}=${color.open}${printed}${color.close}`
  }).join('')
}

function markupChildren(children, config, indentation, depth, refs, print) {
  return children.map((child) => {
    const { content } = config.colors
    const printed = typeof child === 'string' ? content.open + escapeHTML(child) + content.close : print(child, config, indentation, depth, refs)
    return config.spacingOuter + indentation + printed
  }).join('')
}

function element(type, props, children, config, indentation) {
  const { open, close } = config.colors.tag
  const attributes = props && close + props + config.spacingOuter + indentation + open
  const rest = children ? `>${close}${children}${config.spacingOuter}${indentation}${open}</${type}` : `${props && !config.min ? '' : ' '}/`
  return `${open}<${type}${attributes}${rest}>${close}`
}

function leaf(type, config) {
  const { open, close } = config.colors.tag
  return `${open}<${type}${close} …${open} />${close}`
}

const ELEMENT = 1
const TEXT = 3
const COMMENT = 8
const FRAGMENT = 11

function isCustomElement(node) {
  if (typeof node.tagName === 'string' && node.tagName.includes('-')) return true
  try {
    return typeof node.hasAttribute === 'function' && node.hasAttribute('is')
  } catch {
    return false
  }
}

function isNode(value) {
  const name = value?.constructor?.name
  if (!name) return false
  const type = value.nodeType
  if (type === ELEMENT) return /^(?:(?:HTML|SVG)\w*)?Element$/.test(name) || isCustomElement(value)
  return (type === TEXT && name === 'Text') || (type === COMMENT && name === 'Comment') || (type === FRAGMENT && name === 'DocumentFragment')
}

// Blank text would only add empty lines, so a filtered tree drops it too.
function filtered(nodes, filterNode) {
  if (!filterNode) return nodes
  return nodes.filter((node) => node.nodeType !== TEXT || (node.data || '').trim().length > 0).filter(filterNode)
}

function printNode(node, config, indentation, depth, refs, print, filterNode) {
  const { content, comment } = config.colors
  if (node.nodeType === TEXT) return content.open + escapeHTML(node.data) + content.close
  if (node.nodeType === COMMENT) return `${comment.open}<!--${escapeHTML(node.data)}-->${comment.close}`
  const fragment = node.nodeType === FRAGMENT
  const type = fragment ? 'DocumentFragment' : node.tagName.toLowerCase()
  if (++depth > config.maxDepth) return leaf(type, config)
  const children = filtered(Array.from(node.childNodes || node.children), filterNode)
  const shadow = filtered(fragment || !node.shadowRoot ? [] : Array.from(node.shadowRoot.children), filterNode)
  const attributes = fragment ? {} : attributesOf([...node.attributes])
  const names = fragment ? [] : Array.from(node.attributes, (attribute) => attribute.name).sort()
  const inner = indentation + config.indent
  // The props are printed before the children, which the output budget notices.
  const props = markupProps(names, attributes, config, inner, depth, refs, print)
  let body = ''
  if (shadow.length && config.printShadowRoot !== false) {
    body = `${config.spacingOuter + inner}#shadow-root${markupChildren(shadow, config, inner + config.indent, depth, refs, print)}`
  }
  body += markupChildren(children, config, inner, depth, refs, print)
  return element(type, props, body, config, indentation)
}

export function createDOMElementFilter(filterNode) {
  return {
    test: isNode,
    serialize: (node, config, indentation, depth, refs, print) => printNode(node, config, indentation, depth, refs, print, filterNode),
  }
}

const DOMElement = createDOMElementFilter()

const SENTINELS = Object.fromEntries(['ITERABLE', 'LIST', 'KEYED', 'MAP', 'ORDERED', 'RECORD', 'SEQ', 'SET', 'STACK'].map((name) => [name, `@@__IMMUTABLE_${name}__@@`]))

// A record of Immutable 3 also has `entries`, so read its keys instead.
function* recordEntries(record) {
  for (const key of record._keys) yield [key, record.get(key)]
}

const Immutable = {
  // `=== true` because a mock of CSS modules returns the key for every key.
  test: (value) => value && (value[SENTINELS.ITERABLE] === true || value[SENTINELS.RECORD] === true),
  serialize(value, config, indentation, depth, refs, print) {
    const is = (name) => value[SENTINELS[name]]
    const ordered = is('ORDERED') ? 'Ordered' : ''
    let kind = 'Record'
    if (is('MAP')) kind = `${ordered}Map`
    else if (is('LIST')) kind = 'List'
    else if (is('SET')) kind = `${ordered}Set`
    else if (is('STACK')) kind = 'Stack'
    else if (is('SEQ')) kind = 'Seq'
    const name = `Immutable.${kind === 'Record' ? value._name || 'Record' : kind}`
    if (++depth > config.maxDepth) return `[${name}]`
    const pairs = (iterator) => `${name} {${entries(iterator, config, indentation, depth, refs, print, ': ')}}`
    const items = () => `${name} [${values(value.values(), config, indentation, depth, refs, print)}]`
    if (is('MAP')) return pairs(value.entries())
    if (kind === 'Record') return pairs(recordEntries(value))
    if (kind !== 'Seq') return items()
    // A lazy sequence has nothing to show yet.
    if (is('KEYED')) return value._iter || value._object ? pairs(value.entries()) : `${name} {…}`
    return value._iter || value._array || value._collection || value._iterable ? items() : `${name} […]`
  },
}

// React 18 marks elements with `react.element`, React 19 with another symbol.
const LEGACY_ELEMENT = Symbol.for('react.element')
const REACT_ELEMENT = Symbol.for('react.transitional.element')
const react = (name) => Symbol.for(`react.${name}`)

function typeName(node) {
  const { type } = node
  if (typeof type === 'string') return type
  if (typeof type === 'function') return type.displayName || type.name || 'Unknown'
  if (type === react('fragment')) return 'React.Fragment'
  if (type === react('suspense')) return 'React.Suspense'
  if (typeof type !== 'object' || type === null) return 'UNDEFINED'
  const legacy = node.$$typeof === LEGACY_ELEMENT
  const kind = type.$$typeof
  if (kind === react(legacy ? 'provider' : 'context')) return 'Context.Provider'
  if (kind === react(legacy ? 'context' : 'consumer')) return 'Context.Consumer'
  if (kind === react('forward_ref')) {
    if (type.displayName) return type.displayName
    const name = type.render.displayName || type.render.name || ''
    return name === '' ? 'ForwardRef' : `ForwardRef(${name})`
  }
  if (kind === react('memo')) {
    const name = type.displayName || type.type.displayName || type.type.name || ''
    return name === '' ? 'Memo' : `Memo(${name})`
  }
  return 'UNDEFINED'
}

function childList(child, list = []) {
  if (Array.isArray(child)) for (const item of child) childList(item, list)
  else if (child != null && child !== false && child !== '') list.push(child)
  return list
}

const definedKeys = (props) => Object.keys(props).filter((key) => props[key] !== undefined).sort()

const ReactElement = {
  test: (value) => value != null && typeof value === 'object' && (value.$$typeof === REACT_ELEMENT || value.$$typeof === LEGACY_ELEMENT),
  serialize(node, config, indentation, depth, refs, print) {
    if (++depth > config.maxDepth) return leaf(typeName(node), config)
    const inner = indentation + config.indent
    const keys = definedKeys(node.props).filter((key) => key !== 'children')
    return element(typeName(node), markupProps(keys, node.props, config, inner, depth, refs, print), markupChildren(childList(node.props.children), config, inner, depth, refs, print), config, indentation)
  },
}

const testJson = Symbol.for('react.test.json')

const ReactTestComponent = {
  test: (value) => value && value.$$typeof === testJson,
  serialize(node, config, indentation, depth, refs, print) {
    if (++depth > config.maxDepth) return leaf(node.type, config)
    const inner = indentation + config.indent
    const props = node.props ? markupProps(definedKeys(node.props), node.props, config, inner, depth, refs, print) : ''
    const children = node.children ? markupChildren(node.children, config, inner, depth, refs, print) : ''
    return element(node.type, props, children, config, indentation)
  },
}

const ErrorPlugin = {
  test: (value) => value && value instanceof Error,
  serialize(error, config, indentation, depth, refs, print) {
    if (refs.includes(error)) return '[Circular]'
    refs = [...refs, error]
    const tooDeep = ++depth > config.maxDepth
    const { message, cause, ...rest } = error
    const shown = {
      message,
      ...cause !== undefined && { cause },
      ...error instanceof AggregateError && { errors: error.errors },
      ...rest,
    }
    const name = error.name !== 'Error' ? error.name : constructorName(error)
    return tooDeep ? `[${name}]` : `${name} {${properties(shown, config, indentation, depth, refs, print, null)}}`
  },
}

export const plugins = { AsymmetricMatcher, DOMCollection, DOMElement, Immutable, ReactElement, ReactTestComponent, Error: ErrorPlugin }

function constructorName(value) {
  return (typeof value.constructor === 'function' && value.constructor.name) || 'Object'
}

const printFunction = (value, config) => config.printFunctionName ? `[Function ${value.name || 'anonymous'}]` : '[Function]'
const printSymbol = (value) => symbolToString.call(value).replace(/^Symbol\((.*)\)(.*)$/, 'Symbol($1)')

// Values without children. `null` means that there are some.
function basic(value, config) {
  if (value === true || value === false || value === undefined || value === null) return `${value}`
  switch (typeof value) {
    case 'number': return Object.is(value, -0) ? '-0' : String(value)
    case 'bigint': return `${value}n`
    case 'string': {
      const quote = config.singleQuote ? "'" : '"'
      if (!config.escapeString) return quote + value + quote
      return quote + value.replaceAll(config.singleQuote ? /['\\]/g : /["\\]/g, '\\$&') + quote
    }
    case 'function': return printFunction(value, config)
    case 'symbol': return printSymbol(value)
  }
  const tag = toTag.call(value)
  if (tag === '[object WeakMap]') return 'WeakMap {}'
  if (tag === '[object WeakSet]') return 'WeakSet {}'
  if (tag === '[object Function]' || tag === '[object GeneratorFunction]') return printFunction(value, config)
  if (tag === '[object Symbol]') return printSymbol(value)
  if (tag === '[object Date]') return Number.isNaN(+value) ? 'Date { NaN }' : toISOString.call(value)
  if (tag === '[object RegExp]') {
    const source = regExpToString.call(value)
    return config.escapeRegex ? source.replaceAll(/[$()*+.?[\\\]^{|}]/g, '\\$&') : source
  }
  if (tag === '[object Error]' || value instanceof Error) return `[${errorToString.call(value)}]`
  return null
}

function complex(value, config, indentation, depth, refs, calledToJSON) {
  if (refs.includes(value)) return '[Circular]'
  refs = [...refs, value]
  const tooDeep = ++depth > config.maxDepth
  if (config.callToJSON && !tooDeep && value.toJSON && typeof value.toJSON === 'function' && !calledToJSON) {
    return printer(value.toJSON(), config, indentation, depth, refs, true)
  }
  const tag = toTag.call(value)
  const items = () => listItems(value, config, indentation, depth, refs, printer)
  if (tag === '[object Arguments]') return tooDeep ? '[Arguments]' : `${config.min ? '' : 'Arguments '}[${items()}]`
  if (ARRAY_TAGS.has(tag)) {
    const name = value.constructor.name
    if (tooDeep) return `[${name}]`
    return `${!config.printBasicPrototype && name === 'Array' ? '' : `${name} `}[${items()}]`
  }
  if (tag === '[object Map]') return tooDeep ? '[Map]' : `Map {${entries(value.entries(), config, indentation, depth, refs, printer, ' => ', value.size)}}`
  if (tag === '[object Set]') return tooDeep ? '[Set]' : `Set {${values(value.values(), config, indentation, depth, refs, printer, value.size)}}`
  const name = constructorName(value)
  // The window of jsdom cannot be walked.
  if (tooDeep || (typeof window !== 'undefined' && value === window)) return `[${name}]`
  return `${!config.printBasicPrototype && name === 'Object' ? '' : `${name} `}{${properties(value, config, indentation, depth, refs, printer)}}`
}

class PrettyFormatPluginError extends Error {
  constructor(message, stack) {
    super(message)
    this.stack = stack
    this.name = 'PrettyFormatPluginError'
  }
}

function guard(run) {
  try {
    return run()
  } catch (error) {
    throw new PrettyFormatPluginError(error.message, error.stack)
  }
}

const findPlugin = (value, config) => config.plugins.find((plugin) => guard(() => plugin.test(value)))

function runPlugin(plugin, value, config, indentation, depth, refs) {
  const printed = guard(() => {
    if (plugin.serialize != null) return plugin.serialize(value, config, indentation, depth, refs, printer)
    // The older form of plugins.
    const inner = indentation + config.indent
    return plugin.print(
      value,
      (child) => printer(child, config, indentation, depth, refs),
      (text) => inner + text.replaceAll('\n', `\n${inner}`),
      { edgeSpacing: config.spacingOuter, min: config.min, spacing: config.spacingInner },
      config.colors,
    )
  })
  if (typeof printed !== 'string') throw new TypeError(`pretty-format: Plugin must return type "string" but instead returned "${typeof printed}".`)
  return printed
}

function printer(value, config, indentation, depth, refs, calledToJSON) {
  const plugin = findPlugin(value, config)
  const result = plugin ? runPlugin(plugin, value, config, indentation, depth, refs) : basic(value, config) ?? complex(value, config, indentation, depth, refs, calledToJSON)
  // A budget for each depth, so that a huge value stops early.
  config.lengths[depth] = (config.lengths[depth] ?? 0) + result.length
  if (config.lengths[depth] > config.maxOutputLength) config.maxDepth = 0
  return result
}

const OPTIONS = ['callToJSON', 'compareKeys', 'escapeRegex', 'escapeString', 'highlight', 'indent', 'maxDepth', 'maxOutputLength', 'maxWidth', 'min', 'plugins', 'printBasicPrototype', 'printFunctionName', 'printShadowRoot', 'theme', 'singleQuote', 'quoteKeys', 'spacingInner', 'spacingOuter']

// Colours are never wanted here, but plugins read them.
const COLORS = Object.fromEntries(['comment', 'content', 'prop', 'tag', 'value'].map((key) => [key, { open: '', close: '' }]))

function configFrom(options) {
  for (const key of Object.keys(options)) {
    if (!OPTIONS.includes(key)) throw new Error(`pretty-format: Unknown option "${key}".`)
  }
  if (options.min && options.indent !== undefined && options.indent !== 0) throw new Error('pretty-format: Options "min" and "indent" cannot be used together.')
  const min = options.min ?? false
  return {
    callToJSON: options.callToJSON ?? true,
    colors: COLORS,
    compareKeys: typeof options.compareKeys === 'function' || options.compareKeys === null ? options.compareKeys : undefined,
    escapeRegex: options.escapeRegex ?? false,
    escapeString: options.escapeString ?? true,
    indent: options.min ? '' : ' '.repeat(options.indent ?? 2),
    maxDepth: options.maxDepth ?? Infinity,
    maxOutputLength: options.maxOutputLength ?? 1e6,
    maxWidth: options.maxWidth ?? Infinity,
    min,
    plugins: options.plugins ?? [],
    printBasicPrototype: options.printBasicPrototype ?? !options.min,
    printFunctionName: options.printFunctionName ?? true,
    printShadowRoot: options.printShadowRoot ?? true,
    spacingInner: options.spacingInner ?? (options.min ? ' ' : '\n'),
    spacingOuter: options.spacingOuter ?? (options.min ? '' : '\n'),
    singleQuote: options.singleQuote ?? false,
    quoteKeys: options.quoteKeys ?? true,
    lengths: [],
  }
}

export function format(value, options) {
  const config = configFrom(options || {})
  const plugin = findPlugin(value, config)
  if (plugin) return runPlugin(plugin, value, config, '', 0, [])
  return basic(value, config) ?? complex(value, config, '', 0, [])
}

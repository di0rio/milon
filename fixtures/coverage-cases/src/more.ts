export const more = () => {
  if (typeof document === 'undefined') {
    return 'node'
  } else {
    return 'dom'
  }
}
export type T = string
export const text = 'á é 日本 😀'; export const after = () => (text.length > 3 ? 'long' : 'short')

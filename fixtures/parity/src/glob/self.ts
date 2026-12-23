export const siblings = Object.keys(import.meta.glob('./*.ts'))
export const counter = { value: 0 }
export const parent = import.meta.glob(['../*.json'], { eager: true, import: 'default' })

import { fileURLToPath } from 'node:url'
import { version } from 'vite'

// Vite 8 compiles with Oxc, and older versions with esbuild.
const factories =
  Number.parseInt(version) < 8
    ? { esbuild: { jsx: 'transform', jsxFactory: 'h', jsxFragment: 'Fragment', jsxImportSource: 'source' } }
    : { oxc: { jsx: { runtime: 'classic', pragma: 'h', pragmaFrag: 'Fragment', importSource: 'source' } } }
const alias = { 'source/jsx-dev-runtime': fileURLToPath(new URL('./jsx-dev-runtime.ts', import.meta.url)) }

export default {
  test: {
    projects: [
      { test: { name: 'tsconfig', include: ['tsconfig/*.tsx'] } },
      { ...factories, resolve: { alias }, test: { name: 'config', include: ['config/*.tsx'] } },
    ],
  },
}

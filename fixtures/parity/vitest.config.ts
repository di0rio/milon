import { fileURLToPath } from 'node:url'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)), 'counter-package': fileURLToPath(new URL('./packages/node_modules/counter-package/index.js', import.meta.url)), 'waiting-package': fileURLToPath(new URL('./packages/node_modules/waiting-package/index.js', import.meta.url)), 'shadow-package': fileURLToPath(new URL('./packages/node_modules/shadow-package/index.js', import.meta.url)), 'esm-package': fileURLToPath(new URL('./packages/node_modules/esm-package/index.js', import.meta.url)) } },
  test: { setupFiles: ['./src/setup.ts'], testTimeout: 2000, env: { FROM_CONFIG: 'yes' } },
})

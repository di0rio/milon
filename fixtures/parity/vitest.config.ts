import { defineConfig } from 'vitest/config'

export default defineConfig({
  resolve: { alias: { '@': new URL('./src', import.meta.url).pathname, 'counter-package': new URL('./packages/node_modules/counter-package/index.js', import.meta.url).pathname } },
  test: { setupFiles: ['./src/setup.ts'], testTimeout: 400, env: { FROM_CONFIG: 'yes' } },
})

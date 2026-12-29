// Starts `worker.mjs` with the code that V8 compiled for an earlier worker.
import { readdirSync } from 'node:fs'
import module from 'node:module'
import { fileURLToPath } from 'node:url'

// In milon's own folder, which no other user can write to. It has a part for each Node.js.
module.enableCompileCache(fileURLToPath(new URL('v8', import.meta.url)))
await import('./worker.mjs')
try {
  // milon kills its workers, so nothing would be saved at the end.
  if (readdirSync(module.getCompileCacheDir()).length === 0) module.flushCompileCache()
} catch {
  // Without a cache it only starts slower.
}

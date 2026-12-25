// Builds the publishable package in npm/dist/milon, with the binary of every system inside.
// One package of about 4 MB is easier to publish and to understand than one per system.
//
//   node npm/pack.mjs <folder>            every target, from <folder>/<target>/milon[.exe]
//   node npm/pack.mjs <folder> linux-x64  only this one, for a local try
import { chmodSync, copyFileSync, cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const [binaries, only] = process.argv.slice(2)
const here = import.meta.dirname
const root = join(here, '..')
const dist = join(here, 'dist')
const folder = join(dist, 'milon')

const targets = Object.keys(JSON.parse(readFileSync(join(here, 'targets.json'), 'utf8')))
const main = JSON.parse(readFileSync(join(here, 'milon/package.json'), 'utf8'))
// Cargo.toml is the one place that holds the version.
main.version = /\[workspace\.package\]\s+version = "([^"]+)"/.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))[1]

rmSync(dist, { recursive: true, force: true })
cpSync(join(here, 'milon'), folder, { recursive: true })
writeFileSync(join(folder, 'package.json'), `${JSON.stringify(main, null, 2)}\n`)
copyFileSync(join(root, 'LICENSE'), join(folder, 'LICENSE'))

// npm does not serve files from the repository, so images and pages need full links.
const repo = 'di0rio/milon'
const readme = readFileSync(join(root, 'README.md'), 'utf8')
  .replaceAll(/(["(])((?:design|\.github)\/)/g, `$1https://raw.githubusercontent.com/${repo}/main/$2`)
  .replaceAll(/\]\((README\.pt-BR\.md|AGENTS\.md|SECURITY\.md|LICENSE|docs\/gaps\.md)\)/g, `](https://github.com/${repo}/blob/main/$1)`)
writeFileSync(join(folder, 'README.md'), readme)

for (const target of only ? [only] : targets) {
  const binary = target.startsWith('win32') ? 'milon.exe' : 'milon'
  const to = join(folder, 'binaries', target)
  mkdirSync(to, { recursive: true })
  copyFileSync(join(binaries, target, binary), join(to, binary))
  // CI artifacts lose the executable bit.
  chmodSync(join(to, binary), 0o755)
}
console.log(`npm/dist/milon is ready with version ${main.version}`)

// Builds the publishable package in npm/dist/milon, with the binary of every system inside.
// One package of about 21 MB is easier to publish and to understand than one per system.
//
//   node npm/pack.mjs <folder>            every target, from <folder>/<target>/milon[.exe]
//   node npm/pack.mjs <folder> linux-x64  only this one, for a local try
import { execFileSync } from 'node:child_process'
import { chmodSync, copyFileSync, cpSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'

const [binaries, only] = process.argv.slice(2)
const here = import.meta.dirname
const root = join(here, '..')
const dist = join(here, 'dist')
const folder = join(dist, 'milon')

const systems = JSON.parse(readFileSync(join(here, 'targets.json'), 'utf8'))
const targets = Object.keys(systems)
const main = JSON.parse(readFileSync(join(here, 'milon/package.json'), 'utf8'))
// Cargo.toml is the one place that holds the version.
main.version = /\[workspace\.package\]\s+version = "([^"]+)"/.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))[1]

rmSync(dist, { recursive: true, force: true })
cpSync(join(here, 'milon'), folder, { recursive: true })
writeFileSync(join(folder, 'package.json'), `${JSON.stringify(main, null, 2)}\n`)
copyFileSync(join(root, 'LICENSE'), join(folder, 'LICENSE'))
// Code that a package took from somewhere else, with a licence of its own.
const INNER = { 'regex-syntax': ['src/unicode_tables/LICENSE-UNICODE'], 'tracing-core': ['src/spin/LICENSE'] }
writeFileSync(join(folder, 'THIRD-PARTY-LICENSES.txt'), licenses())
// Rust comes with this file, for programs that contain its standard library.
const rust = execFileSync('rustc', ['--print', 'sysroot'], { cwd: root, encoding: 'utf8' }).trim()
copyFileSync(join(rust, 'share/doc/rust/COPYRIGHT-library.html'), join(folder, 'RUST-LICENSES.html'))

// npm does not serve files from the repository, so images and pages need full links.
const repo = 'di0rio/milon'
const readme = readFileSync(join(root, 'README.md'), 'utf8')
  .replaceAll(/(["(])((?:design|\.github)\/)/g, `$1https://raw.githubusercontent.com/${repo}/main/$2`)
  .replaceAll(/\]\((README\.pt-BR\.md|AGENTS\.md|SECURITY\.md|LICENSE|docs\/(?:gaps|reports)\.md(?:#[\w-]+)?)\)/g, `](https://github.com/${repo}/blob/main/$1)`)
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

/** The licences of the Rust packages in the binaries, which ask to go along with every copy. */
function licenses() {
  const cargo = (...args) => execFileSync('cargo', [...args, '--locked'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 28 })
  // What only runs while Rust compiles is in no binary.
  const trees = Object.values(systems).map(({ rust }) => cargo('tree', '-p', 'milon', '-e', 'normal,no-proc-macro', '--target', rust, '--prefix', 'none', '-f', '{p}'))
  const used = new Set(trees.join('\n').split('\n').map(line => line.split(' ').slice(0, 2).join(' ')))
  const { packages } = JSON.parse(cargo('metadata', '--format-version', '1'))
  const [, mit] = /(Permission is hereby granted[^]*)/.exec(readFileSync(join(root, 'LICENSE'), 'utf8'))

  // Many packages have the same text.
  const texts = new Map()
  for (const { name, version, source, license, authors, repository, manifest_path } of packages) {
    if (!source || !used.has(`${name} v${version}`)) continue
    const from = dirname(manifest_path)
    const all = readdirSync(from, { withFileTypes: true }).filter(file => file.isFile() && /^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(file.name)).map(file => file.name)
    // Of two licences to choose from, one is enough.
    const wanted = license?.includes(' AND ') ? undefined : license?.includes('MIT') ? /mit/i : license?.includes('Apache') ? /apache/i : undefined
    const chosen = wanted ? all.filter(file => wanted.test(file)) : []
    const found = [...(chosen.length > 0 ? chosen : all), ...(INNER[name] ?? [])].map(file => readFileSync(join(from, file), 'utf8').replaceAll('\r', '').trim())
    if (found.length === 0) {
      if (!license?.includes('MIT')) throw new Error(`${name} ${version} has no licence file, and its licence is ${license}. Add its text here.`)
      found.push(`The package has no file with its licence, which is ${license}.\nAuthors: ${authors.join(', ') || 'see the repository'}\n${repository}\n\n${mit.trim()}`)
    }
    for (const text of found) texts.set(text, [...(texts.get(text) ?? []), `${name} ${version} (${license})`])
  }
  texts.set(readFileSync(join(here, 'licenses/musl.txt'), 'utf8').trim(), ['musl (MIT), in the binaries for Linux'])
  const parts = [...texts].map(([text, names]) => `${names.sort().join('\n')}\n\n${text}\n`).sort()
  return `milon contains the packages below. Each one has the licence that follows its name.\nRUST-LICENSES.html has the ones of the Rust standard library.\n\n${parts.join(`\n${'-'.repeat(80)}\n\n`)}`
}

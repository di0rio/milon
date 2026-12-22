// Builds the publishable packages in npm/dist from compiled binaries.
//
//   node npm/pack.mjs <folder>            every target, from <folder>/<target>/milon[.exe]
//   node npm/pack.mjs <folder> linux-x64  only this one, for a local try
import { chmodSync, copyFileSync, cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const [binaries, only] = process.argv.slice(2)
const here = import.meta.dirname
const root = join(here, '..')
const dist = join(here, 'dist')

const targets = Object.keys(JSON.parse(readFileSync(join(here, 'targets.json'), 'utf8')))
const main = JSON.parse(readFileSync(join(here, 'milon/package.json'), 'utf8'))
// Cargo.toml is the one place that holds the version.
const version = /\[workspace\.package\]\s+version = "([^"]+)"/.exec(readFileSync(join(root, 'Cargo.toml'), 'utf8'))[1]
const shared = {
  version,
  license: main.license,
  repository: { type: 'git', url: 'git+https://github.com/opensoftwarehouse/milon.git' },
}

const write = (folder, value) => writeFileSync(join(folder, 'package.json'), `${JSON.stringify(value, null, 2)}\n`)

rmSync(dist, { recursive: true, force: true })
for (const target of only ? [only] : targets) {
  const [os, cpu] = target.split('-')
  const binary = os === 'win32' ? 'milon.exe' : 'milon'
  const folder = join(dist, `milon-${target}`)
  mkdirSync(folder, { recursive: true })
  copyFileSync(join(binaries, target, binary), join(folder, binary))
  // CI artifacts lose the executable bit.
  chmodSync(join(folder, binary), 0o755)
  copyFileSync(join(root, 'LICENSE'), join(folder, 'LICENSE'))
  writeFileSync(join(folder, 'README.md'), `The ${target} binary of [milon](https://www.npmjs.com/package/milon). Install \`milon\` instead.\n`)
  write(folder, {
    name: `milon-${target}`,
    description: `The ${target} binary of milon`,
    ...shared,
    os: [os],
    cpu: [cpu],
    files: [binary],
    preferUnplugged: true,
  })
}

const folder = join(dist, 'milon')
cpSync(join(here, 'milon'), folder, { recursive: true })
copyFileSync(join(root, 'LICENSE'), join(folder, 'LICENSE'))
// npm does not serve files from the repository, so images need full links.
const raw = 'https://raw.githubusercontent.com/opensoftwarehouse/milon/main/design/'
const readme = readFileSync(join(root, 'README.md'), 'utf8')
writeFileSync(join(folder, 'README.md'), readme.replaceAll(/(["(])design\//g, `$1${raw}`))
write(folder, {
  ...main,
  ...shared,
  optionalDependencies: Object.fromEntries(targets.map(target => [`milon-${target}`, version])),
})
console.log(`npm/dist is ready with version ${version}`)

// Turns svg/ into the raster files that GitHub, npm and browsers need.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { Resvg } from '@resvg/resvg-js'

const at = path => new URL(path, import.meta.url)

const png = (name, width) =>
  new Resvg(readFileSync(at(`svg/${name}.svg`), 'utf8'), { fitTo: { mode: 'width', value: width } }).render().asPng()

// An .ico is a 6 byte header, a 16 byte entry per image, then the images as PNG.
function ico(sizes) {
  const images = sizes.map(size => png('favicon', size))
  const header = Buffer.alloc(6 + 16 * sizes.length)
  header.writeUInt16LE(1, 2)
  header.writeUInt16LE(sizes.length, 4)
  let offset = header.length
  images.forEach((image, i) => {
    const entry = 6 + 16 * i
    header.writeUInt8(sizes[i], entry)
    header.writeUInt8(sizes[i], entry + 1)
    header.writeUInt16LE(1, entry + 4)
    header.writeUInt16LE(32, entry + 6)
    header.writeUInt32LE(image.length, entry + 8)
    header.writeUInt32LE(offset, entry + 12)
    offset += image.length
  })
  return Buffer.concat([header, ...images])
}

mkdirSync(at('png'), { recursive: true })
mkdirSync(at('web'), { recursive: true })

for (const color of ['black', 'white', 'lime']) writeFileSync(at(`png/symbol-${color}.png`), png(`symbol-${color}`, 1024))
for (const name of ['horizontal-black', 'horizontal-white', 'horizontal-on-dark', 'stacked-black', 'stacked-white', 'stacked-on-dark'])
  writeFileSync(at(`png/${name}.png`), png(name, 1200))
writeFileSync(at('png/social.png'), png('social', 1280))
writeFileSync(at('png/board.png'), png('board', 1600))

copyFileSync(at('svg/favicon.svg'), at('web/favicon.svg'))
writeFileSync(at('web/favicon.ico'), ico([16, 32, 48]))
writeFileSync(at('web/apple-touch-icon.png'), png('app-icon', 180))
for (const size of [192, 512]) writeFileSync(at(`web/icon-${size}.png`), png('app-icon', size))

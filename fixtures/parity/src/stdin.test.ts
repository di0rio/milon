import { expect, it } from 'vitest'

it('hears nothing on stdin and can stop it', async () => {
  const heard: string[] = []
  process.stdin.on('data', data => heard.push(String(data)))
  await import('./uses-math')
  process.stdin.pause()
  await import('./note.txt?raw')
  process.stdin.unref()
  expect(heard).toEqual([])
})

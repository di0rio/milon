// @vitest-environment jsdom
import { expect, it } from 'vitest'

// These parts of jsdom load, or read files next to them, only when a page uses them.
it('uses what jsdom loads late', { timeout: 15_000 }, () => {
  const sheet = document.createElement('style')
  sheet.textContent = 'p { color: red } @media print { p { color: blue } }'
  document.head.append(sheet)
  const paragraph = document.body.appendChild(document.createElement('p'))
  expect(getComputedStyle(paragraph).display).toBe('block')
  expect(sheet.sheet?.cssRules).toHaveLength(2)
  const request = new XMLHttpRequest()
  request.open('GET', 'data:text/plain,hello', false)
  request.send()
  expect(request.responseText).toBe('hello')
  expect(new DOMParser().parseFromString('<a><b/></a>', 'text/xml').querySelector('b')).not.toBeNull()
})

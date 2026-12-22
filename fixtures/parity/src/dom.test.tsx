// @vitest-environment jsdom
// @vitest-environment-options { "url": "https://milon.test/page" }
import { expect, it } from 'vitest'

it('has a page', () => {
  document.body.innerHTML = '<button>ok</button>'
  expect(document.querySelector('button')?.textContent).toBe('ok')
  expect(window).toBe(globalThis)
  expect(location.pathname).toBe('/page')
  localStorage.setItem('a', '1')
  expect(new Event('x')).toBeInstanceOf(Event)
})

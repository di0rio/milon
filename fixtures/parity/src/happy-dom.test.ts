// @vitest-environment happy-dom
// @vitest-environment-options { "url": "https://milon.test/path" }
import * as again from 'happy-dom'
import { expect, it, vi } from 'vitest'

it('gives the page that the options ask for', () => {
  expect(location.href).toBe('https://milon.test/path')
  expect(navigator.userAgent).toContain('HappyDOM')
  expect(window).toBe(globalThis)
})

it('runs custom elements, events and observers', async () => {
  const connected = vi.fn()
  customElements.define(
    'x-note',
    class extends HTMLElement {
      connectedCallback() {
        connected(this.getAttribute('title'))
        this.attachShadow({ mode: 'open' }).innerHTML = '<slot></slot>'
      }
    },
  )
  const seen = vi.fn()
  new MutationObserver(seen).observe(document.body, { childList: true })
  document.body.innerHTML = '<x-note title="a">text</x-note>'
  expect(connected).toHaveBeenCalledWith('a')
  await vi.waitFor(() => expect(seen).toHaveBeenCalled())
  const clicked = vi.fn()
  document.querySelector('x-note')!.addEventListener('click', event => clicked(event instanceof Event, event.bubbles))
  document.querySelector<HTMLElement>('x-note')!.click()
  expect(clicked).toHaveBeenCalledWith(true, true)
})

it('has the web classes of the page', async () => {
  expect(new URL('b', 'https://a.test/').href).toBe('https://a.test/b')
  expect(await new Response('{"a":1}').json()).toEqual({ a: 1 })
  expect(new FormData().get('x')).toBeNull()
  expect(new DOMParser().parseFromString('<p>1</p>', 'text/html').querySelector('p')!.textContent).toBe('1')
})

it('can be imported by a test too', () => {
  const window = new again.Window({ url: 'https://other.test' })
  window.document.body.innerHTML = '<p>2</p>'
  expect(window.document.querySelector('p')!.textContent).toBe('2')
  expect(Object.keys(again)).toContain('GlobalWindow')
})

it('explains a failure', () => {
  expect(document.createElement('p')).toBe(null)
})

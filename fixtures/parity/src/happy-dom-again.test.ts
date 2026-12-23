// @vitest-environment happy-dom
import { expect, it } from 'vitest'

it('starts with a page of its own', () => {
  expect(document.body.innerHTML).toBe('')
  expect(customElements.get('x-note')).toBeUndefined()
  expect(location.href).toBe('http://localhost:3000/')
})

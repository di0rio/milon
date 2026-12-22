// @vitest-environment jsdom
import { expect, it } from 'vitest'

it('has a new page', () => {
  expect(document.body.innerHTML).toBe('')
  expect(localStorage.getItem('a')).toBeNull()
})

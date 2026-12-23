import crypto from 'node:crypto'
import { expect, it, vi } from 'vitest'
import styles from './box.module.css'
it('class name while createHash is replaced', () => {
  const real = styles.box
  const spy = vi.spyOn(crypto, 'createHash').mockImplementation(() => { throw new Error('mocked') })
  expect(styles.box).toBe(real)
  expect(spy).not.toHaveBeenCalled()
})

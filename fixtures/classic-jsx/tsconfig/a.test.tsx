import { expect, it } from 'vitest'
import { Fragment, h } from '../h'

it('compiles JSX to calls of the factory', () => {
  const element = (
    <>
      <p id="a">hi</p>
    </>
  )
  expect(element).toMatchObject({ tag: Fragment, children: [{ tag: 'p', props: { id: 'a' }, children: ['hi'] }] })
})

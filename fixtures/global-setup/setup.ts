import type { TestProject } from 'vitest/node'

export default function setup(project: TestProject): () => void {
  process.env.FROM_SETUP = 'set'
  delete process.env.DELETE_ME
  project.provide('port', 1234)
  project.provide('list', [])
  return () => console.error('global teardown ran')
}

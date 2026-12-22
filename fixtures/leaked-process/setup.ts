import { spawn } from 'node:child_process'

// Leaves the process group and keeps our stdout open, then the engine dies.
export const setup = () => {
  spawn('sleep', ['30'], { detached: true, stdio: 'inherit' })
  process.kill(process.pid, 'SIGKILL')
}

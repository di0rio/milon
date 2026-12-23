export default {
  test: {
    coverage: { include: ['src/**'], reporter: ['json'], reportsDirectory: process.env.REPORT },
    projects: ['node', 'jsdom'].map(environment => ({ extends: true, test: { name: environment, environment } })),
  },
}

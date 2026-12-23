// The reporter that does not exist makes the report fail after the tests.
export default { test: { globalSetup: './setup.ts', coverage: { enabled: true, reporter: ['./no-such-reporter.cjs'] } } }

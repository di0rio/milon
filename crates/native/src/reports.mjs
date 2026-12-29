// Goes in front of the scripts that start Vitest, `probe.mjs` and `vitest_adapter.mjs`.

// These only print, and milon prints by itself.
const PRINTERS = ['default', 'basic', 'verbose', 'dot', 'tree', 'minimal', 'agent', 'tap', 'tap-flat', 'hanging-process', 'github-actions']

/** The reports that the project's config asks for, once Vitest started. */
let reports

/** Uses `reporter` instead of the ones in the config. Vitest 5 forgets those when it gets others as an option. */
const replaceReporters = reporter => ({
  name: 'milon:reporters',
  enforce: 'pre',
  config(config) {
    const test = (config.test ??= {})
    reports ??= readReports(test)
    test.reporters = [reporter]
  },
})

function readReports({ reporters, outputFile }) {
  // Without reporters in the config, Vitest uses this one in GitHub Actions.
  const found = { junit: null, ignored: [], github_summary: reporters == null ? true : null }
  for (const entry of [reporters ?? []].flat()) {
    const [reporter, options] = [entry].flat()
    const name = typeof reporter === 'string' ? reporter : (reporter?.constructor?.name ?? 'custom')
    const file = options?.outputFile ?? (typeof outputFile === 'string' ? outputFile : outputFile?.[name])
    if (name === 'junit' && file) found.junit = file
    else if (name === 'github-actions') found.github_summary = options?.jobSummary?.enabled !== false
    else if (!PRINTERS.includes(name)) found.ignored.push(name)
  }
  return found
}


/** Keeps the coverage for `milon merge`, instead of a report that knows only one part. */
function keepForMerge(provider, file) {
  // The merge adds the files without tests. Here they would hide that another part ran them:
  // each compiler gives its own positions, and the same line would count twice.
  let untested = false
  provider.getCoverageMapForUncoveredFiles = async () => {
    untested = true
    return provider.createCoverageMap()
  }
  provider.reportCoverage = async coverage => {
    // Vitest empties the folder of the report, which can hold this one.
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, JSON.stringify({ root: process.cwd(), untested, coverage }))
    // As in Vitest's own. From Vitest 5 this frees the folder of the report for the next run.
    await provider.cleanAfterRun?.()
  }
}

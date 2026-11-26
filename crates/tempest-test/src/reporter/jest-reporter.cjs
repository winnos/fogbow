function write(record) {
  const marker = process.env.TEMPEST_TEST_MARKER;
  if (marker !== undefined) {
    process.stdout.write(marker + JSON.stringify(record) + '\n');
  }
}

module.exports = class TempestReporter {
  constructor(globalConfig) {
    this.verbose = !!(globalConfig && globalConfig.verbose);
  }

  onTestCaseStart(test, info) {
    write({
      event: 'start',
      file: test.path,
      names: [...info.ancestorTitles, info.title],
    });
  }

  onTestCaseResult(test, result) {
    write({
      event: 'result',
      file: test.path,
      names: [...result.ancestorTitles, result.title],
      status: ['passed', 'failed', 'todo'].includes(result.status) ? result.status : 'skipped',
      line: result.location?.line ?? null,
      duration: result.duration,
      messages: result.failureMessages || [],
    });
  }

  onTestFileResult(test, result) {
    if (!this.verbose) {
      for (const entry of result.console || []) {
        process.stderr.write(entry.message + '\n');
      }
    }
    write({
      event: 'file',
      file: test.path,
      failed: result.numFailingTests > 0 || !!result.testExecError,
      message: result.testExecError
        ? result.failureMessage || String(result.testExecError.message || '')
        : null,
    });
  }
};

function write(record) {
  const marker = process.env.TEMPEST_TEST_MARKER;
  if (marker !== undefined) {
    process.stdout.write(marker + JSON.stringify(record) + '\n');
  }
}

function names(testCase) {
  const chain = [];
  for (let node = testCase; node && node.type !== 'module'; node = node.parent) {
    chain.push(node.name);
  }
  return chain.reverse();
}

export default class TempestReporter {
  onTestCaseReady(testCase) {
    write({
      event: 'start',
      file: testCase.module.moduleId,
      names: names(testCase),
    });
  }

  onTestCaseResult(testCase) {
    const result = testCase.result();
    let status = result.state;
    if (status !== 'passed' && status !== 'failed') {
      status = testCase.options?.mode === 'todo' ? 'todo' : 'skipped';
    }
    write({
      event: 'result',
      file: testCase.module.moduleId,
      names: names(testCase),
      status,
      line: testCase.location?.line ?? null,
      messages: (result.errors || []).map(error => error.stack || error.message || ''),
    });
  }

  onTestModuleEnd(module) {
    const errors = module.errors();
    write({
      event: 'file',
      file: module.moduleId,
      failed: module.state() === 'failed',
      message: errors.length ? errors.map(error => error.message).join('\n') : null,
    });
  }
}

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
  tests = new Map();

  onTestModuleCollected(module) {
    for (const test of module.children.allTests()) {
      this.tests.set(test.id, { pending: [] });
    }
  }

  onTestCaseReady(testCase) {
    const test = {
      file: testCase.module.moduleId,
      names: names(testCase),
    };
    const pending = this.tests.get(testCase.id)?.pending ?? [];
    this.tests.set(testCase.id, { test });
    write({ event: 'start', ...test });
    // Console RPCs can arrive before the batched test lifecycle events.
    for (const log of pending) this.onUserConsoleLog(log);
  }

  onUserConsoleLog(log) {
    const entry = this.tests.get(log.taskId);
    if (!entry) return;
    if (entry.pending) {
      entry.pending.push(log);
      return;
    }
    write({
      event: 'console',
      ...entry.test,
      stderr: log.type === 'stderr',
      text: log.content,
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
      duration: testCase.diagnostic()?.duration,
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

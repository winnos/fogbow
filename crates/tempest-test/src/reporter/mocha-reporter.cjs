const fs = require('node:fs');
const path = require('node:path');

function write(record) {
  const marker = process.env.TEMPEST_TEST_MARKER;
  if (marker !== undefined) {
    process.stdout.write(marker + JSON.stringify(record) + '\n');
  }
}

function chain(test) {
  return test.$$titlePath ?? test.titlePath();
}

function message(error, file) {
  const stack = error?.stack || String(error?.message || error);
  const relative = path.relative(process.cwd(), file);
  return stack.split('\n').map(line => {
    if (!line.trimStart().startsWith('at ')) return line;
    return line.replace(`(${relative}:`, `(${file}:`).replace(`at ${relative}:`, `at ${file}:`);
  }).join('\n');
}

function stackFile(error) {
  for (const line of (error?.stack || '').split('\n')) {
    const frame = line.trim().match(/^at (.+):\d+:\d+\)?$/);
    if (!frame) continue;
    const file = path.resolve(frame[1].split(' (').at(-1));
    if (fs.existsSync(file)) return file;
  }
}

module.exports = class TempestReporter {
  constructor(runner) {
    const files = new Map();
    let lastStarted;

    const readFile = file => {
      if (!files.has(file)) files.set(file, { results: new Map(), errors: [] });
      return files.get(file);
    };

    const result = (file, names, status, errors = []) => {
      if (!file || names.length === 0) return;
      const entry = readFile(file);
      const key = JSON.stringify(names);
      const messages = status === 'failed'
        ? [...(entry.results.get(key)?.messages || []), ...errors]
        : [];
      entry.results.set(key, { names, status, messages });
      write({ event: 'result', file, names, status, line: null, messages });
    };

    runner.on('test', test => {
      if (!test.file) return;
      const names = chain(test);
      readFile(test.file);
      lastStarted = { file: test.file, names };
      write({ event: 'start', file: test.file, names });
    });
    runner.on('pass', test => result(test.file, chain(test), 'passed'));
    runner.on('pending', test => result(test.file, chain(test), 'skipped'));
    runner.on('fail', (test, error) => {
      const target = test.ctx?.currentTest;
      const each = test.type === 'hook' && /^"(before|after) each" hook/.test(test.title);
      const current = each && lastStarted && (!target || target.title === lastStarted.names.at(-1))
        ? lastStarted
        : undefined;
      const file = current?.file ?? test.file ?? target?.file ?? stackFile(error);
      if (!file) {
        process.stderr.write((error?.stack || String(error)) + '\n');
        return;
      }
      const failure = message(error, file);
      if (test.type !== 'hook') {
        result(file, chain(test), 'failed', [failure]);
        return;
      }
      if (current) {
        result(file, current.names, 'failed', [failure]);
      } else {
        readFile(file).errors.push(failure);
      }
    });

    runner.once('end', () => {
      const testResults = [];
      for (const [file, { results, errors }] of files) {
        const tests = [...results.values()];
        const failed = errors.length > 0 || tests.some(test => test.status === 'failed');
        const message = errors.length ? errors.join('\n') : null;
        write({ event: 'file', file, failed, message });
        testResults.push({
          name: file,
          status: failed ? 'failed' : 'passed',
          message,
          assertionResults: tests.map(({ names, status, messages }) => ({
            ancestorTitles: names.slice(0, -1),
            title: names.at(-1),
            status,
            failureMessages: messages,
          })),
        });
      }
      const output = process.env.TEMPEST_TEST_REPORT;
      if (output !== undefined) fs.writeFileSync(output, JSON.stringify({ testResults }));
    });
  }
};

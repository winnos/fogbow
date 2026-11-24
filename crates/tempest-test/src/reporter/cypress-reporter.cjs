const fs = require('node:fs');
const path = require('node:path');

module.exports = class TempestReporter {
  constructor(runner) {
    const marker = process.env.TEMPEST_TEST_MARKER;
    const output = process.env.TEMPEST_TEST_REPORT;
    const results = new Map();
    const errors = [];
    let lastStarted;

    // Cypress clears test.file in its Mocha events and sets file on the root suite.
    const spec = () => runner.suite?.file && path.resolve(runner.suite.file);
    const chain = test => test.$$titlePath ?? test.titlePath();
    const write = (event, file, fields) => {
      if (marker !== undefined && file) {
        process.stdout.write(marker + JSON.stringify({ event, file, ...fields }) + '\n');
      }
    };
    const result = (names, status, failures = []) => {
      if (names.length === 0) return;
      const key = JSON.stringify(names);
      const messages = status === 'failed'
        ? [...(results.get(key)?.messages || []), ...failures]
        : [];
      results.set(key, { names, status, messages });
      write('result', spec(), { names, status, messages });
    };

    runner.on('test', test => {
      lastStarted = chain(test);
      write('start', spec(), { names: lastStarted });
    });
    runner.on('pass', test => result(chain(test), 'passed'));
    runner.on('pending', test => result(chain(test), 'skipped'));
    runner.on('fail', (test, error) => {
      const failure = error?.stack || String(error?.message || error);
      if (test.type !== 'hook') {
        result(chain(test), 'failed', [failure]);
      } else if (lastStarted && /^"(before|after) each" hook/.test(test.title)
        && (!test.ctx?.currentTest || test.ctx.currentTest.title === lastStarted.at(-1))) {
        result(lastStarted, 'failed', [failure]);
      } else {
        errors.push(failure);
      }
    });

    runner.once('end', () => {
      const file = spec();
      if (!file) return;
      const tests = [...results.values()];
      const failed = errors.length > 0 || tests.some(test => test.status === 'failed');
      const message = errors.length ? errors.join('\n') : null;
      write('file', file, { failed, message });
      if (output === undefined) return;
      const report = fs.existsSync(output)
        ? JSON.parse(fs.readFileSync(output, 'utf8'))
        : { testResults: [] };
      report.testResults.push({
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
      fs.writeFileSync(output, JSON.stringify(report));
    });
  }
};

import { writeFileSync } from 'node:fs';
import { stripVTControlCharacters } from 'node:util';

function write(record) {
  const marker = process.env.TEMPEST_TEST_MARKER;
  if (marker !== undefined) {
    process.stdout.write(marker + JSON.stringify(record) + '\n');
  }
}

const priority = { skipped: 0, passed: 1, failed: 2 };

function errorText(error) {
  return error.stack || error.message || error.value || String(error);
}

export default class TempestReporter {
  attempts = new Map();
  hadRunError = false;

  onBegin(config) {
    if (config.configFile) write({ event: 'root', path: config.rootDir });
  }

  onTestBegin(test) {
    write({ event: 'start', file: test.location.file, names: test.titlePath().slice(3) });
  }

  onTestEnd(test, result) {
    const [, project, , ...names] = test.titlePath();
    const file = test.location.file;
    const line = test.location.line;
    let status = 'failed';
    if (result.status === 'skipped') status = 'skipped';
    else if (result.status === test.expectedStatus) status = 'passed';
    const messages = result.errors.map(error => {
      const text = stripVTControlCharacters(errorText(error));
      return project ? `[${project}] ${text}` : text;
    });
    this.attempts.set(test.id, { file, names, line, status, messages });
    write({ event: 'result', file, names, status, line, messages });
  }

  onStdOut(chunk) {
    process.stderr.write(chunk);
  }

  onStdErr(chunk) {
    process.stderr.write(chunk);
  }

  onError(error) {
    this.hadRunError = true;
    process.stderr.write(errorText(error) + '\n');
  }

  onEnd() {
    const files = new Map();
    for (const { file, names, line, status, messages } of this.attempts.values()) {
      if (!files.has(file)) files.set(file, new Map());
      const results = files.get(file);
      const key = JSON.stringify(names);
      const existing = results.get(key);
      if (!existing) {
        results.set(key, { names, line, status, messages: [...messages] });
      } else {
        if (priority[status] > priority[existing.status]) existing.status = status;
        existing.messages.push(...messages);
      }
    }

    const testResults = [];
    for (const [file, results] of files) {
      const tests = [...results.values()];
      const failed = tests.some(test => test.status === 'failed');
      write({ event: 'file', file, failed, message: null });
      testResults.push({
        name: file,
        status: failed ? 'failed' : 'passed',
        assertionResults: tests.map(({ names, line, status, messages }) => ({
          ancestorTitles: names.slice(0, -1),
          title: names.at(-1),
          location: { line },
          status,
          failureMessages: status === 'failed' ? messages : [],
        })),
      });
    }
    const output = process.env.TEMPEST_TEST_REPORT;
    if (output !== undefined && !this.hadRunError) {
      writeFileSync(output, JSON.stringify({ testResults }));
    }
  }
}

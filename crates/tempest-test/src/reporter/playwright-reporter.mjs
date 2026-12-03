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
    write({ event: 'projects', names: [...new Set(config.projects.map(project => project.name))] });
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
    const attachments = result.attachments
      .filter(attachment => attachment.path)
      .map(({ name, contentType, path }) => ({ name, contentType, path }));
    const outcome = { file, names, line, status, messages, project, duration: result.duration, attachments };
    this.attempts.set(test.id, outcome);
    write({ event: 'result', ...outcome });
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
    for (const outcome of this.attempts.values()) {
      if (!files.has(outcome.file)) files.set(outcome.file, new Map());
      const results = files.get(outcome.file);
      const key = JSON.stringify([outcome.project, ...outcome.names]);
      const existing = results.get(key);
      if (!existing) {
        results.set(key, { ...outcome, messages: [...outcome.messages], attachments: [...outcome.attachments] });
      } else {
        if (priority[outcome.status] > priority[existing.status]) existing.status = outcome.status;
        existing.duration += outcome.duration;
        existing.messages.push(...outcome.messages);
        existing.attachments.push(...outcome.attachments);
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
        assertionResults: tests.map(({ names, line, status, messages, project, duration, attachments }) => ({
          ancestorTitles: names.slice(0, -1),
          title: names.at(-1),
          location: { line },
          status,
          project,
          duration,
          attachments,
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

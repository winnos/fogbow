module.exports = function TempestReporter(config, emitter, fileList, formatError) {
  const marker = process.env.TEMPEST_TEST_MARKER;
  const emit = record => {
    if (marker) process.stdout.write(`${marker}${JSON.stringify(record)}\n`);
  };

  let lastFiles;
  const emitFiles = files => {
    const paths = files.served.map(file => file.originalPath || file.path);
    const snapshot = JSON.stringify(paths);
    if (snapshot === lastFiles) return;
    lastFiles = snapshot;
    emit({ event: 'files', paths, frameworks: config.frameworks });
  };
  emitter.on('file_list_modified', emitFiles);
  this.onRunStart = () => emitFiles(fileList.files);

  this.onSpecComplete = (_browser, result) => {
    emit({
      event: 'result',
      names: [...result.suite, result.description],
      status: result.skipped ? 'skipped' : result.success ? 'passed' : 'failed',
      messages: (result.log || []).map(message => formatError(message)),
    });
  };
  this.onBrowserError = (_browser, error) => {
    emit({
      event: 'file',
      file: process.env.TEMPEST_KARMA_CONFIG,
      failed: true,
      message: formatError(error).trim(),
    });
  };
};

module.exports.$inject = ['config', 'emitter', 'fileList', 'formatError'];

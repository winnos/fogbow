const path = require('node:path');
const Reporter = require('./karma-reporter.cjs');

module.exports = config => {
  const userConfigPath = process.env.TEMPEST_KARMA_CONFIG;
  const userConfig = require(userConfigPath);
  const finish = () => {
    const userConfigDir = path.dirname(userConfigPath);
    const client = { ...config.client };
    const grep = process.env.TEMPEST_KARMA_GREP;
    if (grep) {
      // Jasmine distinguishes regexp literals from plain text. Mocha accepts
      // the expression directly and reads its own `client.mocha` options.
      const pattern = grep.replace(/[\n\r\u2028\u2029]/g, ch => `\\u${ch.charCodeAt(0).toString(16).padStart(4, '0')}`);
      const mocha = config.frameworks.includes('mocha') && !config.frameworks.includes('jasmine');
      const args = Array.isArray(client.args) ? client.args : client.args ? [client.args] : [];
      client.args = [...args, '--grep', mocha ? pattern : `/${pattern}/`];
      client.mocha = { ...client.mocha, grep: pattern };
    }
    const plugins = [...config.plugins, { 'reporter:tempest': ['type', Reporter] }];
    const reporters = [...config.reporters, 'tempest'];
    const dir = process.env.TEMPEST_KARMA_COVERAGE;
    if (dir) {
      if (!reporters.includes('coverage')) reporters.push('coverage');
      if (!plugins.some(plugin => plugin === 'karma-*' || plugin === 'karma-coverage' ||
          plugin?.['reporter:coverage'])) {
        plugins.push(require(require.resolve('karma-coverage', { paths: [userConfigDir] })));
      }
      config.coverageReporter = {
        dir,
        subdir: '.',
        reporters: [{ type: 'json', subdir: '.', file: 'coverage-final.json' }],
      };
    }
    config.set({
      basePath: path.resolve(userConfigDir, config.basePath || '.'),
      plugins,
      reporters,
      singleRun: true,
      autoWatch: false,
      client,
    });
  };
  const pending = (userConfig.default ?? userConfig)(config);
  return pending?.then ? pending.then(finish) : finish();
};

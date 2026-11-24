const path = require('node:path');
const Reporter = require('./karma-reporter.cjs');

module.exports = config => {
  const userConfigPath = process.env.TEMPEST_KARMA_CONFIG;
  const userConfig = require(userConfigPath);
  const finish = () => {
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
    config.set({
      basePath: path.resolve(path.dirname(userConfigPath), config.basePath || '.'),
      plugins: [...config.plugins, { 'reporter:tempest': ['type', Reporter] }],
      reporters: [...config.reporters, 'tempest'],
      singleRun: true,
      autoWatch: false,
      client,
    });
  };
  const pending = (userConfig.default ?? userConfig)(config);
  return pending?.then ? pending.then(finish) : finish();
};

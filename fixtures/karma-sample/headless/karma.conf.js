module.exports = config => {
  config.set({
    basePath: '.',
    frameworks: ['jasmine'],
    browsers: ['ChromeHeadless'],
    hostname: '127.0.0.1',
    files: ['smoke.test.js'],
  });
};

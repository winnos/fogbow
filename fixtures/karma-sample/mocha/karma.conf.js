module.exports = config => {
  config.set({
    frameworks: ['mocha'],
    browsers: ['jsdom'],
    hostname: '127.0.0.1',
    files: ['../src/math.js', 'math.test.js'],
    plugins: ['karma-mocha', 'karma-jsdom-launcher'],
    preprocessors: process.env.TEMPEST_KARMA_COVERAGE ? { '../src/math.js': ['coverage'] } : {},
  });
};

module.exports = config => {
  config.set({
    frameworks: ['mocha'],
    browsers: ['jsdom'],
    hostname: '127.0.0.1',
    files: ['math.test.js'],
  });
};

module.exports = config => {
  config.set({
    frameworks: ['jasmine'],
    browsers: ['jsdom'],
    hostname: '127.0.0.1',
    files: ['src/**/*.js'],
    preprocessors: { 'src/math.js': ['coverage'] },
    client: { jasmine: { random: false } },
  });
};

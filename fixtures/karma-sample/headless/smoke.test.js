it('runs in ChromeHeadless', () => {
  expect(navigator.userAgent).toContain('HeadlessChrome');
});

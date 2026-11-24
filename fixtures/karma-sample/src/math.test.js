describe('math', () => {
  describe('add', () => {
    it('adds two numbers', () => {
      expect(add(1, 2)).toBe(3);
    });

    it('fails on purpose', () => {
      expect(add(1, 2)).toBe(4);
    });

    // A focused spec would exclude the rest of the fixture in an unfiltered run.
    if (window.__karma__.config.args.some(arg => arg.includes('focused alias'))) {
      fit('focused alias', () => {
        expect(add(2, 3)).toBe(5);
      });
    }

    xit('skipped alias', () => {
      expect(add(0, 3)).toBe(3);
    });
  });
});

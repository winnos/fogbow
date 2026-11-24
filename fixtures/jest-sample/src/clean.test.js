const { sign } = require('./shape');

test('stays green', () => {
  expect(2 * 2).toBe(4);
  expect(sign(2)).toBe('positive');
});

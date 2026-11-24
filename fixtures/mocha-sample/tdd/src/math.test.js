const assert = require('node:assert/strict');

suite('math', () => {
  test('adds two numbers', () => {
    assert.equal(1 + 2, 3);
  });

  test('fails on purpose', () => {
    assert.equal(1 + 2, 4);
  });
});

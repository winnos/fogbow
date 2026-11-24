const assert = require('node:assert/strict');

describe('math', () => {
  describe('add', () => {
    it('adds two numbers', () => {
      assert.equal(1 + 2, 3);
    });

    it('fails on purpose', () => {
      assert.equal(1 + 2, 4);
    });

    it.skip('is skipped', () => {});
    it('is planned');
  });

  [1, 2].forEach(n => {
    it(`echoes ${n}`, () => {
      assert.equal(Number(String(n)), n);
    });
  });
});

context('multiplication', () => {
  specify('multiplies two numbers', () => {
    assert.equal(2 * 3, 6);
  });
});

it('top level (parens) passes', () => {
  assert.equal(1 + 1, 2);
});

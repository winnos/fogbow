const assert = require('node:assert/strict');
const { sign } = require('./shape');

it('stays green', () => {
  assert.equal(sign(2), 'positive');
});

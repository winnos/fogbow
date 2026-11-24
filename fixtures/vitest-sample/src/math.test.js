import { describe, it, test, expect } from 'vitest';
describe('math', () => {
  describe('add', () => {
    it('adds two numbers', () => {
      expect(1 + 2).toBe(3);
    });
    it('fails on purpose', () => {
      expect(1 + 1).toBe(3);
    });
  });
  it.skip('is skipped', () => {});
  it.todo('is planned');
  it.each([[1, 1], [2, 2]])('echoes %i', (a, b) => {
    expect(a).toBe(b);
  });
});
test('top level (parens) passes', () => {
  console.log('hello from test');
  expect(true).toBe(true);
});

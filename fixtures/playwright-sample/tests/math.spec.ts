import { expect, test } from '@playwright/test';

test.describe('math', () => {
  test.describe('add', () => {
    test.beforeEach(() => {
      expect(Number.isInteger(1)).toBe(true);
    });

    test('adds two numbers', async () => {
      await test.step('add the numbers', () => {
        expect(1 + 2).toBe(3);
      });
    });

    test('fails on purpose', () => {
      expect(1 + 2).toBe(4);
    });

    test.skip('is skipped', () => {});
    test.fixme('is planned', () => {});
  });
});

test('top level (parens) passes', () => {
  expect(1 + 1).toBe(2);
});

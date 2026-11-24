# Vitest fixture

Run `./prepare.sh` to install the exact versions in `package-lock.json`.
`src/math.test.js` includes one deliberately failing test, and `tempest-test`
asserts the test and failure line numbers.

The MPL-2.0 `lightningcss` dependency is transitive and test-only, and is never linked into Tempest or distributed with it.

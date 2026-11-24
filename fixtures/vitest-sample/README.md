# Vitest fixture

Run `./prepare.sh` to install the exact versions in `package-lock.json`.
`src/math.test.js` includes one deliberately failing test, and `tempest-test`
asserts the test and failure line numbers.

`src/shape.js` provides a coverage target. The V8 provider
(`@vitest/coverage-v8` 5.1.0) must match the Vitest version.

The MPL-2.0 `lightningcss` dependency is transitive and test-only, and is never linked into Tempest or distributed with it.

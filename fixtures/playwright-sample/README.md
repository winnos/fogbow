# Playwright fixture

Run `./prepare.sh` to install Playwright 1.65.0 from the committed lockfile
using a temporary npm cache. The script prevents browser downloads. The
tests use Node and Playwright's HTTP request fixture, so they require no
browser. `tests/math.spec.ts` includes one deliberately failing test.

`@playwright/test`, `playwright` and `playwright-core` are Apache-2.0
licensed, fixture-only development dependencies.

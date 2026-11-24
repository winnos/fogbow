# Karma fixture

Run `./prepare.sh` to install the pinned packages from the lockfile using a
temporary npm cache. The direct dependencies are all MIT licensed.

| Package | Version |
| --- | --- |
| karma | 6.4.4 |
| karma-jasmine | 5.1.0 |
| jasmine-core | 5.9.0 |
| karma-coverage | 2.2.1 |
| karma-jsdom-launcher | 23.0.0 |
| jsdom | 26.1.0 |
| karma-mocha | 2.0.1 |
| mocha | 12.0.3 |
| karma-chrome-launcher | 3.2.0 |

`node_modules/.bin/karma start --single-run` runs the Jasmine specs in jsdom
with one deliberate failure. The `mocha/` and `headless/` sub-packages use
the parent's install. `mocha/` uses Mocha in jsdom and `headless/` uses a
system Chrome or Chromium in headless mode. Preparation downloads no browsers.

The lockfile also contains transitive packages under Apache-2.0,
BlueOak-1.0.0, BSD-2-Clause, BSD-3-Clause, CC-BY-4.0, ISC, MIT-0 and PSF-2.0.
These fixture dependencies are never linked or distributed with Tempest.

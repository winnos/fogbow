# Test-runner core

`tempest-test` is a GPUI-free backend for Jest, Vitest, Karma, Mocha, Playwright and Cypress.
[Public exports](../crates/tempest-test/src/lib.rs)

## Detection

`detect` walks from the canonical package directory up to and including the
canonical project root. The nearest `package.json` with a string entry
under `dependencies` or `devDependencies` determines the runner. The
precedence within a manifest is Vitest, Jest, Karma, Mocha, Playwright, then Cypress.
Playwright's declaration is `@playwright/test` and its binary is `playwright`.

Detection searches the same directories for the selected runner's executable
under `node_modules/.bin`. A declared runner with no executable has
`bin: None`. Without a declaration, detection tries executables in the
same precedence order. `detect_all` lists every kind declared or installed
in the bounded ancestry, in precedence order. Leave `TestRequest.runner`
unset to use `detect`, or specify a kind from `detect_all`. Detection reads
files without launching a process or requiring folder trust. [Detection implementation](../crates/tempest-test/src/detect.rs)

## Listing tests

`list_tests` scans the supplied JavaScript, JSX, TypeScript or TSX text using
the `tempest-syntax` tree-sitter grammars. It accepts unsaved editor text.
It recognizes `describe` and `suite` as suites, `it` and `test` as tests,
and the `.only`, `.skip` and `.todo` modifiers. A call is marked `dynamic`
when it uses `.each` or its name must be computed at runtime. Lines are
1-based and use the call's start line.

`list_tests_for` applies the selected runner's syntax. Mocha adds the BDD
`context` and `specify` aliases and supports TDD `suite` and `test`.
Cypress also recognizes `context` and `specify` and their `.only` and `.skip` variants.
Mocha's `exports` interface is outside static listing. Playwright lists
`test.describe` and its suite modifiers, plus `test`, `test.only` and
named `test.skip` and `test.fixme` declarations. Hooks, steps and
configuration calls are excluded from Playwright listings.
Karma adds Jasmine's `fdescribe` and `fit` as focused declarations, and
`xdescribe` and `xit` as skipped declarations. During a run, Tempest uses
the Mocha dialect if the evaluated Karma config enables Mocha and omits
Jasmine.
[Listing implementation](../crates/tempest-test/src/discover.rs)

## Running

`run` takes a project root, package directory, caller-supplied PATH and one
of four scopes. It can run all tests, one file, one test by its name chain,
or the failed tests returned by `TestTree::failed`. It reloads persisted
folder trust before resolving the runner and again before starting it.
The installed runner starts in the package directory, with Node.js on PATH.

Use `run_on` with a selected interpreter to run Jest, Vitest or Mocha remotely.
Test results, file markers and failure locations map back to local project paths.
[Remote interpreters](remote-interpreters.md)

```text
jest --json --outputFile=<file> --testLocationInResults --reporters=<reporter.cjs>
vitest run --reporter=<reporter.mjs> --reporter=json --outputFile.json=<file> --includeTaskLocation
karma start <karma.conf.cjs> --single-run --no-auto-watch
mocha --reporter <reporter.cjs> [<file>] [--grep <pattern>]
playwright test --reporter=<reporter.mjs> [--test-list=<file>]
cypress run [--e2e | --component] --reporter <reporter.cjs> [--spec <file>]
```

Scoped Jest, Vitest and Mocha runs pass the selected path. Jest also
receives `--runTestsByPath`. For a named selection, Jest and Vitest use
`-t` and Mocha uses `--grep`. The anchored pattern escapes name components
and joins them with a space for Jest and Mocha or ` > ` for Vitest.
Several name chains in a file form alternatives in the same expression.
Whole-file runs omit the name pattern.

Karma uses a private wrapper config that loads `TEMPEST_KARMA_CONFIG` and
adds the Tempest reporter. Tempest looks for `karma.conf.js` and
`karma.conf.cjs` in the package directory, then in its `.config/` directory.
An omitted `basePath` uses the user config's directory, and relative values
resolve from the same directory. The wrapper uses the project's configured
browsers. It passes `TEMPEST_KARMA_GREP` through the Jasmine and Mocha
adapters. Each scope starts Karma once. A file selection narrows explicitly
listed `.test.*` and `.spec.*` files when the selected spec is listed that
way. File selections with dynamic names run without grep and filter the
results by attributed path. If Karma emits results and Tempest cannot match
any to the selected scope, the run is incomplete and returns a nonzero code.

Playwright uses one extra `playwright test --list` invocation per scoped
run to obtain the evaluated test root from the reporter. The preflight
uses the trusted package and supports cancellation. Tempest terminates the
preflight after 60 seconds and falls back to a whole-file selection. A test-list line
contains a path relative to that root followed by its title chain,
delimited by ` › `. Whole-file lines contain the path alone. Titles
containing a delimiter, newline or surrounding whitespace use the
whole-file form. Test lists require a Playwright config in the package
directory. If the preflight fails or the path cannot be expressed in a
list under the reported root, Tempest uses a whole-file selection and
filters the results by exact path and title. Playwright's `--grep` is used only for debug launches.

Cypress runs headlessly with Tempest's embedded reporter in place of the
feature spec's `--reporter json`. Each selected file gets a separate `--spec`
invocation. Because Cypress interprets that argument as a comma-separated list
of globs, paths containing `*`, `?`, `[`, `]`, `{`, `}`, `!`, `(`, `)`, `,` or
`\` return `UnselectablePath` before any invocation. Tempest applies exact name
chains to events and reports after Cypress runs the selected file. The project's
video and screenshot settings apply.

Tempest reads the first `cypress.config.*` in the package directory in
`ts`, `js`, `mjs`, `cjs`, `mts`, `cts` order. It scans the exported object or
the object passed to `defineConfig` for `e2e`, `component` and their literal
`specPattern` strings or string arrays. It defaults to
`cypress/e2e/**/*.cy.{js,jsx,ts,tsx}` and `**/*.cy.{js,jsx,ts,tsx}`,
respectively, when a pattern is absent or computed. If the config is absent,
unreadable, oversized or does not expose either mode, Tempest runs e2e mode.
A selected spec uses the matching mode, with e2e taking precedence when both
match. An unmatched selection uses the sole declared mode when available,
and e2e otherwise. An all-tests run starts with e2e when planned. Tempest
skips a mode whose literal pattern matches no files outside `node_modules`
and hidden directories. If the scan reaches its 10,000-entry budget,
Cypress resolves the spec list for all declared modes.
For absent or computed patterns, Cypress resolves the spec list. If every
declared mode is skipped, Tempest returns `NoCypressSpecs`.
[Command construction](../crates/tempest-test/src/command.rs)

## Streaming and the final report

Tempest writes its reporter and sets the JSON report path in a private
temporary directory outside the project. Mocha, Playwright and Cypress read that
path from `TEMPEST_TEST_REPORT`. The reporter emits one JSON record
per stdout line, prefixed by the per-run `TEMPEST_TEST_MARKER`. A test can
read the marker and forge a record, which can only affect the displayed
tree. Jest, Vitest, Mocha, Playwright and Cypress use the runner's JSON report at
exit. When there is no usable report, the tree keeps the streamed results
and `complete` is false.
Ordinary stdout and stderr are delivered as output events.
[Execution implementation](../crates/tempest-test/src/run.rs)

Jest and Vitest supply optional per-test durations in their streamed
results and final JSON reports. Tempest rounds them to whole milliseconds
and exposes them as `duration_ms` on the report and result tree.
Vitest's `onUserConsoleLog` hook attributes console output to individual
tests by task id. Tempest streams it as `TestOutput` with a stdout or
stderr flag and keeps the text on the test node, including after the
final report arrives. Starting that test again clears its prior output.

With the Tempest reporter, non-verbose Jest buffers the test console messages
and supplies them at the end of each file. Tempest writes those messages to
stderr. In verbose mode, which Jest can select automatically for a single
test file, Jest writes the messages to stderr directly. Tempest leaves the
buffer alone in that mode, so each message is printed once.
For a selected Jest test, the available details are its failure messages
and locations plus the file invocation's stdout and stderr. An all-files
invocation supplies the run's stdout and stderr as the fallback.

The Mocha reporter turns per-test hook failures into test results and
suite-level hook failures into file failures. Playwright forwards test
stdout and stderr as stderr. Expected failures count as passed, and unexpected
passes count as failed. A runner-level error such as a spec syntax error
leaves the tree incomplete and prints the error to stderr. The final report
keeps the last attempt for
each project and combines matching tests across projects, with failed
ahead of passed and skipped.

Karma sends the served source paths and the full name chain of each finished
spec. Tempest matches those chains to declarations in the served project
files outside `node_modules`. A file selection prefers the selected file
when it declares an ambiguous chain or uses dynamic titles for an unmatched
chain. Other unmatched or ambiguous chains and browser errors are
attributed to the user config file. Tempest skips indexing and grep discovery
for source files over 1 MiB. Tempest builds its report
from the attributed results and emits one `FileFinished` per file at exit.

Cypress starts a separate Mocha run for each spec. The embedded reporter
resolves the root suite's spec path and appends one JSON line per spec to the
invocation's report while streaming test and file events.

## Result tree

`TestTree` identifies tests by canonical file path and name chain. Pass
canonical paths to `set_listed` so listings reconcile with run results.
Re-listing updates lines and preserves results for matching names and node
kinds. At each level, re-listing retains unmatched results when a dynamic
entry is present and drops them otherwise.

Test statuses are `Unknown`, `Running`, `Passed`, `Failed`, `Skipped` and
`Todo`. Suites and files derive status from their children, with failure
taking precedence over running and passed. A nonempty group is skipped
when all its children are skipped or todo. A runner-reported file failure
also marks the file failed, including when the file could not be loaded.

Failure text ends before the stack frames. The failure location uses the
first stack frame in the test file, with a column when available, and falls
back to the test's own line. [Tree implementation](../crates/tempest-test/src/tree.rs)
[Report parsing](../crates/tempest-test/src/report.rs)

## Filtered runs

Runners can include unselected tests in filtered reports. Tempest filters
results by file and name chain and merges single-test
and failed-rerun results into the existing tree. Rerun-failed uses the tree's
failed selections and applies the path and name filters in a separate
invocation for each file, except Karma, which combines the name chains in
one grep. Multiple invocations run sequentially and share one
completion event. Cancellation stops the current invocation and prevents
the remaining invocations from starting. Jest's
`--onlyFailures` is unused.

`debug_command` resolves the Jest or Vitest Node entry from the installed
package's manifest within the project, including packages hoisted within that
root. It uses the same exact name filter as a normal run. Jest runs in-band
with a one-day test timeout. Vitest disables its test timeout. Neither command
adds the Tempest reporter.

## Coverage

Set `TestRequest.coverage` to request per-file line and branch hit counts.
`FileCoverage::line_state` classifies executable lines as covered, partial
or uncovered. Branches are grouped at the decision line when the report
provides it.

| Runner | Flags and requirements |
| --- | --- |
| Jest | `--coverage --coverageReporters=json --coverageDirectory=<dir>` |
| Vitest | `--coverage.enabled=true --coverage.reporter=json --coverage.reportsDirectory=<dir> --coverage.reportOnFailure=true`. Install `@vitest/coverage-v8` or `@vitest/coverage-istanbul` within the package ancestry. Tempest passes `--coverage.provider=istanbul` when only Istanbul is installed. |
| Karma | The wrapper adds the `karma-coverage` reporter. `TEMPEST_KARMA_COVERAGE` names the private directory for `coverage-final.json`. Install `karma-coverage` within the package ancestry and configure instrumentation in the user's `preprocessors`. |
| Mocha | Tempest starts `c8` with `--reporter=json --report-dir=<dir> --temp-directory=<dir>/raw` and the normal Mocha command. It falls back to `nyc` with `--temp-dir=<dir>/raw`. The executables must be in the ancestry from the package through the project root. |
| Playwright | A coverage request returns `CoverageUnavailable` before any runner process starts. |
| Cypress | A coverage request returns `CoverageUnavailable` before any runner process starts. |

The worker reads `coverage-final.json` from each invocation's temporary
directory. The run emits one `TestEvent::Coverage` immediately before
`Completed`, and the event leaves `TestTree` untouched. A missing or
invalid report makes coverage incomplete and preserves the test results.
A cancelled run omits the coverage event. Hit counts are summed across
invocations in the same run. Under Mocha, a failed rerun can load the
configured suite once per selected file and count shared execution more
than once.

The Karma coverage run assumes a single browser and reads Istanbul JSON
from `karma-coverage`. LCOV and `karma-coverage-istanbul-reporter` are
outside the Karma run path.

`parse_istanbul` and `parse_lcov` import reports independently of a test
run. Relative paths resolve against the supplied base, and only files
inside the project root are included. An invalid lcov record makes the
result incomplete while valid records are retained. [Coverage implementation](../crates/tempest-test/src/coverage.rs)

## Limits

- A scanned `.each` template or computed name needs a file run to resolve
  concrete names before a single test can be selected.
- Jest's `it.skip` results appear in the final report only.
- Duplicate full name chains share a leaf, and Jest's space-joined names can be ambiguous. Jest's `-t` is case-insensitive, so extra matches can affect the exit code even when their results are filtered out.
- Mocha appends the selected file to the configured `spec` list. Extra
  tests can make the invocation slower or change its exit code. Mocha's
  reporter supplies stack frames for failures, and source listings supply
  test declaration lines.
- Playwright clears its configured output directory, usually
  `test-results/`, at the start of each test invocation. Runs and failed
  reruns against the same package can replace earlier artifacts.
  Concurrent runs share that directory.
- Karma supports plain `karma start`. Angular CLI `ng test` and
  `karma.conf.ts` are outside this path. Bundled setups attribute results
  to the config file when Karma serves only the bundle. Karma has no
  running state per test.
- Cypress needs an additional plugin such as `@cypress/grep` for filtering by
  test name. Tempest runs the whole file for a single-test selection. A failed
  rerun launches Cypress once per file. Linux requires Xvfb. Launchpad and
  `cypress open` are outside the backend.
- Tempest does not evaluate Cypress configs to choose a testing mode. Computed
  mode declarations fall back to e2e, and computed spec patterns use the mode's
  default for file classification.
- The backend runs on Unix.

## Fixtures and tests

The fixtures pin Jest 30.5.2, Vitest 5.1.0, Karma 6.4.4, Mocha 12.0.3,
Playwright 1.65.0 and Cypress 14.5.4. Vitest also pins Vite 8.3.7 and its V8 coverage provider 5.1.0.
The Mocha fixture includes c8 12.0.0. Each `prepare.sh` installs from its
lockfile. The Mocha and Playwright scripts create and remove their own
temporary npm caches. Playwright preparation unsets
`PLAYWRIGHT_BROWSERS_PATH` and sets `PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1`.
The Playwright fixture uses Node and HTTP requests, so it requires no
browser. The Karma fixture uses jsdom by default. Its ignored ChromeHeadless
test uses a local Chrome or Chromium, with `CHROME_BIN` as an override.
Cypress preparation skips the binary download. Its ignored tests need the pinned
binary installed in the user cache using the fixture's local CLI.
The Vitest script uses `--legacy-peer-deps` for npm 10.9.9.
[Jest fixture](../fixtures/jest-sample/README.md)
[Vitest fixture](../fixtures/vitest-sample/README.md)
[Karma fixture](../fixtures/karma-sample/README.md)
[Mocha fixture](../fixtures/mocha-sample/README.md)
[Playwright fixture](../fixtures/playwright-sample/README.md)
[Cypress fixture](../fixtures/cypress-sample/README.md)

```sh
(
  cache=$(mktemp -d)
  trap 'rm -rf "$cache"' EXIT
  npm_config_cache="$cache" fixtures/jest-sample/prepare.sh
  npm_config_cache="$cache" fixtures/vitest-sample/prepare.sh
)
fixtures/karma-sample/prepare.sh
fixtures/mocha-sample/prepare.sh
fixtures/playwright-sample/prepare.sh
fixtures/cypress-sample/prepare.sh
cargo test -p tempest-test
cargo test -p tempest-test karma_runs_in_chrome_headless -- --ignored --nocapture
cargo test -p tempest-test cypress -- --ignored --nocapture
```

Detection, listing, command, reporter, report and tree tests run without
Node.js, as do the fake-runner tests. A fake-runner test checks that a
streamed result arrives while the runner is still alive. The real
integration tests require Node.js and the prepared runners. Each affected
case prints a `skipped:` line if a prerequisite is missing.
[Runner tests](../crates/tempest-test/tests/test/run.rs)
[Real integration tests](../crates/tempest-test/tests/test/real.rs)

## Out of scope

Watch mode, snapshot updates, saved coverage suites and cross-run coverage
merging are outside this backend. Directory and glob selection for Mocha debug,
the Playwright locator inspector, and project-tree coverage badges are outside
the current UI.

## Test UI

### Gutter run icons

Open a test file in a trusted project with Jest, Vitest, Mocha or Playwright installed. Click the
gutter icon beside a `describe`, `it` or `test` and choose its Run command.
A describe command selects its statically named descendant tests. If a
descendant has a dynamic name, the command runs the file. To run the entire
active file directly, choose **Run Tests in File** from the command palette.

Gutter icons show the latest result. Play means the test has yet to report.
A check marks a pass, a cross marks a failure, a circle marks a skipped or
todo test, and an open ring marks a running test. The gutter reserves its
space as soon as a test file opens, so test discovery leaves the text column
in place.

Jest file output is the stdout and stderr captured during the runner
invocation that selected that file. For an all-files run, Jest uses one
invocation and the file output is the run output. A client can opt in to
invocation boundaries with `TestRequest::invocation_events`. The start
event lists the selected files, with an empty list for an unscoped invocation.

### Test results window

A run opens the **Tests** tab in the bottom dock. Use the **Tests** command
from the command palette to toggle it. The tree shows each test's status and
duration. Select a row to read its output, and press Enter or double-click
to open its declaration. A failure location opens the exact source line.

The root and file rows show the run's output. A Vitest test shows its own
console lines and failures. A Jest test shows its failures and the output of
the invocation that selected its file. When Jest runs all files in one
invocation, each selected test shows that run's output.

Select a file, suite or test and choose **Run** in the toolbar or **Run Selected**
from its row menu. The menu also offers Debug and Run with Coverage where the
runner supports them. The failure output shows stack frames and links
project-local frames to the source. Use **Show N more** to expand a long stack.

When a package contains both Playwright and another runner, Tempest chooses per
file. Files that import `@playwright/test` or are under Playwright's configured
`testDir` use Playwright.

### Playwright projects and attachments

The Tests toolbar lists discovered Playwright projects and offers **Headed** for
the current session. A trusted project can list projects before the first run.
Power Save skips that background preflight. A result with more than one project
shows project rows under the test. Failing project rows are visible by default
and rerunning failures preserves which projects failed.

Open a trace link to start a **Playwright Trace** Run through the installed
Playwright CLI. Screenshot and video links open externally. Other attachments
show a project-relative path and offer Reveal. Headed debugger and trace viewer
shutdown are pending manual verification.

### Coverage in the workbench

Run Jest, Vitest or Mocha with coverage from the gutter menu or a Tests row.
Use **Rerun with Coverage** in Tests or find **Run Tests with Coverage** in the
command palette. A rerun retains coverage mode and replaces the previous report
when the new run completes. Ordinary test runs leave that report in place.

Open **Coverage** from the Right dock or the command palette. The list shows
covered lines and branches per file and folder. Folder percentages are weighted
by the number of lines or branches. Click a chevron or use Left and Right to
collapse and expand. Enter or double-click opens a file. **Close** clears the
report and removes its gutter lane.

The editor marks covered, partially covered and uncovered lines. Click a mark
to see the hit count or branches taken. Editing the document hides the marks and
preserves the text column. Opening or reloading a file changed on disk also hides
stale marks.

### Rerun and search

**Rerun** repeats the last request, even with a different editor tab active.
**Rerun Failed** selects the failed results. **Stop** cancels the active run.
The search field filters names as you type and keeps the ancestors of every
match. Enter commits marked text while a composition is active. Escape
cancels the mark and keeps the previous query.

### Test and subject

Press ⇧⌘T in a JavaScript or TypeScript file to open its test or subject.
Tempest looks for sibling `.test` and `.spec` files and matching names in
`__tests__`. It checks the current extension before the other JavaScript
and TypeScript extensions. One match opens directly. With several matches,
use the arrow keys and Enter or click a row. When no file matches, the status
bar shows a message.

### Debugging a test

Choose **Debug** under the gutter's run icon or select a result and click
**Debug** in the Tests toolbar. A suite selects its named descendant tests. A
dynamic descendant requires debugging the whole file. Debugging leaves the
Tests tree and its recorded results unchanged. The Debug window's Console tab
shows messages captured by the debugger.

Mocha and Playwright debug use the project-local runner CLI through js-debug.
Playwright runs with one worker and restricts the debug launch to the selected
file and selected test titles. The project selector and Headed toggle apply to
Playwright debug launches too.

#### Vitest file selection

Vitest 5.1 matches positional file filters by prefix or substring. Debugging
`a.test.ts` can also execute tests named the same way in
`a.test.ts.extra.test.ts`. The whole-file fallback can also execute that second
file.

## pytest

Tempest recognizes pytest projects from `pytest.ini`, `conftest.py`,
`[tool.pytest.ini_options]` in `pyproject.toml`, or pytest installed in the
selected environment. Static discovery looks for `test_*.py` and `*_test.py`.
It lists `test_*` functions and methods on `Test*` classes, as well as test
methods on `unittest.TestCase` subclasses. Discovery reads the source.
Custom `python_files` patterns are outside static discovery.

Runs require a trusted folder and use the selected Python to run
`python -m pytest`. Parametrized cases appear under the function after a
run. **Rerun Failed** selects their exact pytest node IDs, including the
parameter IDs. pytest coverage is unavailable.

### Running pytest in the workbench

Open a test file to see its declarations in the Tests window and its
Run controls in the gutter. Discovery reads the open buffer and pauses in
Power Save Mode. You can still run a listed test explicitly.

Run a function from the gutter to run all its parameter cases. Expand
the function in the Tests window after the run to select an individual case.

The selected Python interpreter's environment must have pytest installed.
When pytest is missing, copy the install command from the Python
Interpreter menu. After installation, choose that interpreter again to
refresh availability. Debug Test is unavailable for pytest.

## Cargo

In a trusted project, opening a Rust file in a Cargo package lists its
`#[test]` functions and the inline modules containing them. Discovery uses the
editor buffer and refreshes after edits. Execution uses the saved source, the
nearest in-project `Cargo.toml`, and Cargo from the Run environment.

Choose **Run** in the gutter menu beside a test or module. Cargo runs a single
test by its exact qualified name. A module run matches its qualified path as
a substring of the test name.
**Run Tests in File** selects the Cargo targets that include the active file.
**Run All Tests** runs the Cargo workspace. These commands use the features
configured in **Settings → Languages → Rust**.

Results stream into the Tests window. File paths are relative to the project.
Select a failed test to view its output. The runner marks the file running and
updates each test as libtest reports its result. Rust test debugging and
coverage are unavailable from the gutter.

**Rerun Failed Tests** groups failed tests by Cargo package and target and
passes their exact names to libtest. Failed doctests use `--doc`. When static
discovery cannot find a test, such as a test emitted by a macro, the result
appears under its target's root source file and reruns by its full name.

# Test-runner core

`tempest-test` is a GPUI-free backend for Jest and Vitest.
[Public exports](../crates/tempest-test/src/lib.rs)

## Detection

`detect` walks from the canonical package directory up to and including the
canonical project root. The nearest `package.json` with a string entry for
`jest` or `vitest` under `dependencies` or `devDependencies` determines the
runner. Vitest wins when that manifest declares both.

Detection searches the same directories for the selected runner's executable
under `node_modules/.bin`. A declared runner with no executable has
`bin: None`. Without a declaration, detection tries the Vitest binary first,
then Jest. Detection reads files without launching a process or requiring
folder trust. [Detection implementation](../crates/tempest-test/src/detect.rs)

## Listing tests

`list_tests` scans the supplied JavaScript, JSX, TypeScript or TSX text using
the `tempest-syntax` tree-sitter grammars. It accepts unsaved editor text.
It recognizes `describe` and `suite` as suites, `it` and `test` as tests,
and the `.only`, `.skip` and `.todo` modifiers. A call is marked `dynamic`
when it uses `.each` or its name must be computed at runtime. Lines are
1-based and use the call's start line, matching the runners' locations.
[Listing implementation](../crates/tempest-test/src/discover.rs)

## Running

`run` takes a project root, package directory, caller-supplied PATH and one
of four scopes. It can run all tests, one file, one test by its name chain,
or the failed tests returned by `TestTree::failed`. It reloads persisted
folder trust before resolving the runner and again before starting it.
The installed runner starts in the package directory, with Node.js on PATH.

```text
jest --json --outputFile=<file> --testLocationInResults --reporters=<reporter.cjs>
vitest run --reporter=<reporter.mjs> --reporter=json --outputFile.json=<file> --includeTaskLocation
```

Scoped runs pass the selected file path. Jest also receives
`--runTestsByPath`. An invocation for named tests adds `-t` with an anchored
regular expression. Name components are escaped and joined by a space for
Jest or ` > ` for Vitest. Several name chains from the same file form
alternatives in the same expression. Whole-file invocations omit the name
filter.
[Command construction](../crates/tempest-test/src/command.rs)

## Streaming and the final report

Tempest writes its reporter and sets the JSON report path in a private
temporary directory outside the project. The reporter emits one JSON record
per stdout line, prefixed by the per-run `TEMPEST_TEST_MARKER`. A test can
read the marker and forge a record, which can only affect the displayed
tree. The runner's JSON report is authoritative at exit. When there is no
usable JSON, the tree keeps the streamed results and `complete` is false.
Ordinary stdout and stderr are delivered as output events.
[Execution implementation](../crates/tempest-test/src/run.rs)

With the Tempest reporter, non-verbose Jest buffers the test console messages
and supplies them at the end of each file. Tempest writes those messages to
stderr. In verbose mode, which Jest can select automatically for a single
test file, Jest writes the messages to stderr directly. Tempest leaves the
buffer alone in that mode, so each message is printed once.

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

Jest and Vitest mark unselected tests as pending or skipped in filtered
reports. Tempest filters results by file and name chain and merges single-test
and failed-rerun results into the existing tree. Rerun-failed uses the tree's
failed selections and applies the path and name filters in a separate
invocation for each file. The invocations run sequentially and share one
completion event. Cancellation stops the current invocation and prevents
the remaining invocations from starting. Jest's
`--onlyFailures` is unused.

## Limits

- A scanned `.each` template or computed name needs a file run to resolve
  concrete names before a single test can be selected.
- Jest's `it.skip` results appear in the final report only.
- Vitest's Tempest and JSON reporters leave test `console.log` messages
  unforwarded.
- Duplicate full name chains share a leaf, and Jest's space-joined names can be ambiguous. Jest's `-t` is case-insensitive, so extra matches can affect the exit code even when their results are filtered out.
- The backend runs on Unix.

## Fixtures and tests

The fixtures pin Jest 30.5.2, Vitest 5.1.0 and Vite 8.3.7. Run each
`prepare.sh` from the repository root to install from its lockfile.
The Vitest script uses `--legacy-peer-deps` because npm 10.9.9 otherwise
crashes while resolving Vitest's optional peers.
[Jest fixture](../fixtures/jest-sample/README.md)
[Vitest fixture](../fixtures/vitest-sample/README.md)

```sh
fixtures/jest-sample/prepare.sh
fixtures/vitest-sample/prepare.sh
cargo test -p tempest-test
```

Detection, listing, command, reporter, report and tree tests run without
Node.js, as do the fake-runner tests. A fake-runner test checks that a
streamed result arrives while the runner is still alive. The real
integration tests require Node.js and the prepared runners. Each affected
case prints a `skipped:` line if a prerequisite is missing.
[Runner tests](../crates/tempest-test/tests/test/run.rs)
[Real integration tests](../crates/tempest-test/tests/test/real.rs)

## Out of scope

Coverage, watch mode, snapshot updates, other runners and navigation from a
test to its subject are outside the scope of this backend.

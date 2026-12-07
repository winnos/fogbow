# Contributing to Tempest

## Prerequisites

Use macOS with Xcode and its Metal toolchain, stable Rust 1.90 or later,
and Python 3.10+. Install npm and Node.js 22.22.2 or later on the 22 line,
or 24+. Install `rustfmt`, Clippy and `cargo-deny` for the
checks below. See [Getting started](docs/getting-started.md#requirements)
for toolchain and bundle setup.

## Build and test

From the repository root, prepare the fixtures before the workspace build
and tests.

```sh
fixtures/ts-sample/prepare.sh
fixtures/web-sample/prepare.sh
cargo build --workspace
cargo test --workspace
scripts/test-native-watch.sh
```

Fixture preparation and the first Cargo build may download dependencies.
The default tests use local fixtures and fake servers without contacting
external services. For an offline Cargo invocation after caching dependencies, use
`cargo test --offline --workspace`. Tests that use installed framework servers
or contact external services are opt-in.
[Framework fixtures](fixtures/frameworks-live/README.md) · [Web fixtures](fixtures/web-sample/README.md)

`scripts/test-native-watch.sh` runs the ignored macOS FSEvents delivery tests.
They can be slow on a loaded machine.

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace -- -D clippy::disallowed_methods
cargo deny check licenses
scripts/check-layering.sh
scripts/check-tokens.sh
python3 scripts/test-perf.py
```

- **License check** applies the [dependency license policy](deny.toml), including its exact-version exceptions.
- **Layering check** allows only `tempest` and `tempest-ui` to depend on GPUI. It keeps `tempest-lsp` independent of `tempest-ui` and `tempest-syntax`, and keeps `tempest-ui/src/state/` free of GPUI.
- **Token check** guards the theme adapter boundary and flags raw colors, sizes, fonts and fixed style helpers in UI code.
- **Performance script tests** check the Python measurement and comparison tools. For native measurements, keep the release executable fixed for the set and use the approved targets and fixture pins. [Measurement guide](docs/performance-measurement.md)

### Continuous integration

Every pull request runs three jobs from [the CI workflow](.github/workflows/ci.yml):

- **static** (Linux): formatting, the license check and the token check. On pull requests from forks it also checks the sign-off.
- **lint** (macOS): Clippy, the layering check and the performance script tests.
- **test** (macOS): prepares the `ts-sample`, `web-sample` and `rust-sample` fixtures, then runs `cargo test --offline --workspace`, skipping the known flaky tests named in the workflow.

These are not run in CI. Run them locally when your change touches them:

- `scripts/test-native-watch.sh`: FSEvents delivery has no latency bound on a shared runner.
- `scripts/shots.sh`: needs an interactive display and Screen Recording permission.
- `scripts/perf.sh`: needs a fixed release executable and a specific display.
- `cargo build --release -p tempest`. CI builds debug only; the app-bundle tests run `scripts/bundle-app.sh` with the debug binary.
- Ignored tests that need live services or pinned installs: MySQL, PostgreSQL, SSH, Chrome, debugpy, Cypress, the framework and Python fixtures, and the large TypeScript fixture.

## Screenshots and input

Every new UI surface needs screenshot scenes in Squall Dark and Squall
Light. Register a named scene in the `SCENES` list in
[`crates/tempest-ui/src/state/scenes.rs`](crates/tempest-ui/src/state/scenes.rs)
with the steps that arrange its state. Build a release executable, then
pass a capture label and the scene names to `scripts/shots.sh`. This
example captures the `main` and `completion-doc` scenes in both themes.

```sh
fixtures/ts-sample/prepare.sh
cargo build --release -p tempest
scripts/shots.sh my-change main completion-doc
```

Captures go to `target/shots/<label>/`. Use a fresh label for each run and
keep the release executable fixed for the set. Add each new visual value
as a token in both themes and the schema, then run `scripts/check-tokens.sh`.
See the [visual review](docs/visual-review.md) for full-set captures.

Text fields must support native IME marked text, including composition
updates and commits. Check live input for changed fields, including
Vietnamese Telex composition and candidate placement.

## Commits and clean room

Use one focused conventional commit per change: a single-line subject with no body or AI references.
Non-merge commits in pull requests from forks also carry a `Signed-off-by` trailer. See [Sign-off](#sign-off).
Keep new code and design assets original. Use permissively licensed
dependencies and follow the repository's license policy. Do not copy GPL
code, including Zed editor code, or use JetBrains assets, icons or wording.

See [AGENTS.md](AGENTS.md) for repository rules and agent workflows.

## Sign-off

Every author must sign off their own non-merge commits in a pull request from
a fork under the [Developer Certificate of Origin 1.1](https://developercertificate.org/).
Add your trailer with `git commit -s` using your author email.

If you authored every commit being rebased, make sure your `upstream` remote
points to the repository the pull request targets. Run `git fetch upstream`,
then `git rebase --signoff upstream/main` (use the pull request's base branch
in place of `main`). A commit authored by someone else needs that person's
sign-off. Amend it with their `Signed-off-by` trailer only with their agreement,
or ask them to sign off. After rewriting commits, update the pull request branch
with `git push --force-with-lease`. CI checks the trailer on pull requests from
forks only.

## Review, conduct and security

Tempest has one maintainer, @winnos, who reviews and merges every pull request.
Reviews are best effort. Everyone taking part in the project is expected to
follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities
privately, as described in the [security policy](SECURITY.md), not in a public
issue.

## Contribution license

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in Tempest by you, as defined in the Apache-2.0
license, shall be dual licensed as MIT OR Apache-2.0, without any additional
terms or conditions.
[MIT](LICENSE-MIT) · [Apache-2.0](LICENSE-APACHE)

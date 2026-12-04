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

Use one focused, single-line conventional commit per change, with no body or AI references.
Keep new code and design assets original. Use permissively licensed
dependencies and follow the repository's license policy. Do not copy GPL
code, including Zed editor code, or use JetBrains assets, icons or wording.

See [AGENTS.md](AGENTS.md) for repository rules and agent workflows.

## Contribution license

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in Tempest by you, as defined in the Apache-2.0
license, shall be dual licensed as MIT OR Apache-2.0, without any additional
terms or conditions.
[MIT](LICENSE-MIT) · [Apache-2.0](LICENSE-APACHE)

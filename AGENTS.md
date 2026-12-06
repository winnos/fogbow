# Build and test

```sh
fixtures/ts-sample/prepare.sh
fixtures/web-sample/prepare.sh
fixtures/rust-sample/prepare.sh
cargo build --workspace
cargo test --workspace
scripts/test-native-watch.sh   # FSEvents delivery tests; slow on a loaded host
cargo fmt --all -- --check
cargo deny check licenses
scripts/check-layering.sh
scripts/check-tokens.sh
cargo clippy --workspace -- -D clippy::disallowed_methods
python3 scripts/test-perf.py
cargo build --release -p tempest
```

# Layering

Only tempest and tempest-ui may depend on gpui crates. tempest-lsp must
not depend on tempest-ui or tempest-syntax. Files under
tempest-ui/src/state/ must remain gpui-free.

# Clean room

Never copy Zed GPL code. Use only permissively licensed dependencies;
the project is licensed MIT OR Apache-2.0.

# Commits

One focused conventional commit per item, single line, no body or AI references.
Do not push or open a pull request without an explicit request.

# Native verification

Use [the measurement guide](docs/performance-measurement.md) for native perf and
[the visual bar sheet](docs/visual-review.md) for screenshots. Keep the release
binary fixed across a measurement set; native scripts build nothing. Targets
and fixture pins are approved data, not tuning knobs. A new visual value is a
new token in both Squall themes; run the token gate after changes.

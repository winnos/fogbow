# Build and test

```sh
cargo build --workspace
cargo test --workspace
cargo deny check licenses
scripts/check-layering.sh
scripts/check-tokens.sh
cargo clippy --workspace -- -D clippy::disallowed_methods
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

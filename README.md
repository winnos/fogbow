# Tempest

A native Rust IDE foundation for macOS. The workspace currently contains
six crates and a native three-row toolkit spike; editor behavior is not implemented yet.

Build and test with Rust stable (rustc 1.90 or newer) and the Xcode Metal toolchain:

```sh
cargo build --workspace
cargo test --workspace
```

Run the native toolkit spike:

```sh
cargo run -p tempest
```

`tempest` composes `tempest-ui` and the gpui-free `tempest-text`,
`tempest-syntax`, `tempest-lsp`, and `tempest-project` crates.
Prepare the local manual-test fixture with `fixtures/ts-sample/prepare.sh`. It installs exact-pinned tools inside the fixture and generates ignored performance and stress files.

Run `scripts/check-layering.sh` to verify dependency boundaries.

UI state logic stays gpui-free. The LSP crate does not depend on UI or syntax.

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

Dependency licence notices and the narrowly approved transitive exceptions are
listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

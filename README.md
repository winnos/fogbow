# Tempest

A native Rust IDE foundation for macOS. The workspace currently contains
six empty crates; editor behavior is not implemented yet.

Build and test with Rust stable (rustc 1.90 or newer) and the Xcode Metal toolchain:

```sh
cargo build --workspace
cargo test --workspace
```

Run the scaffold (it currently exits without opening a window):

```sh
cargo run -p tempest
```

`tempest` composes `tempest-ui` and the gpui-free `tempest-text`,
`tempest-syntax`, `tempest-lsp`, and `tempest-project` crates.
UI state logic stays gpui-free. The LSP crate does not depend on UI or syntax.

Licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

Dependency licence notices and the narrowly approved transitive exceptions are
listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

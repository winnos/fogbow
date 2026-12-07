# Native platform dependency licence probe

Fogbow was formerly named Tempest.

Checked on 2026-11-18 after the narrow licence approval. The approved policy
adds 0BSD generally and version-scoped exceptions only for unmodified notify
8.2.2 (CC0-1.0) and option-ext 0.2.0 (MPL-2.0).

The original candidate, gpui-component `=0.10.0` (no optional features) plus
gpui-pre `=0.3.12`, passes `cargo deny check licenses` under this policy:

```text
licenses ok
```

An unrelated local crate declaring MPL-2.0 was injected for one negative
licence test. The same command rejected it; the temporary dependency,
manifest and lockfile changes were restored immediately:

```text
error[rejected]: failed to satisfy license requirements
  ┌─ /var/folders/0s/nwf877z16zz8_npm_qx515km0000gn/T/tempest-unrelated-mpl-qk_x_0_i/Cargo.toml:5:12
  │
5 │ license = "MPL-2.0"
  │            ━━━━━━━
  │            │
  │            rejected: license is not explicitly allowed
  │
  ├ MPL-2.0 - Mozilla Public License 2.0:
  ├   - OSI approved
  ├   - FSF Free/Libre
  ├   - Copyleft
  ├ unrelated-mpl-falsifier v0.1.0
    └── tempest v0.1.0

licenses FAILED

[exit 4]
```

## Native platform adds two unapproved crates

The published gpui-pre 0.3.12 README starts a native application through
`gpui_platform::application()`. gpui-pre itself is the core abstraction;
the earlier candidate graph did not include a native platform implementation.
The matching Apache-2.0 platform facade was tried as:

```toml
gpui-platform = { package = "gpui-pre-platform", version = "=0.3.12", default-features = false, features = ["font-kit"] }
```

It provides `application()` and `current_platform()`, choosing
`gpui_macos::MacPlatform::new` on macOS. Its `font-kit` feature enables actual
glyph rendering. This is the matching snapshot at upstream revision
`d2a4fb6ded7c470be25d1541281da3882495b65b`, not a fallback or a toolkit switch.

The resulting graph is rejected before compilation:

Recorded paths are shortened: `<repo>` is the checkout and `~` is the home directory.

```text
error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/cbindgen-0.28.0/Cargo.toml:41:12
   │
41 │ license = "MPL-2.0"
   │            ━━━━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ MPL-2.0 - Mozilla Public License 2.0:
   ├   - OSI approved
   ├   - FSF Free/Libre
   ├   - Copyleft
   ├ cbindgen v0.28.0
     └── (build) gpui-pre-apple v0.3.12
         ├── gpui-pre-ios v0.3.12
         │   └── gpui-pre-platform v0.3.12
         │       └── tempest v0.1.0
         └── gpui-pre-macos v0.3.12
             └── gpui-pre-platform v0.3.12 (*)

error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/dwrote-0.11.5/Cargo.toml:28:12
   │
28 │ license = "MPL-2.0"
   │            ━━━━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ MPL-2.0 - Mozilla Public License 2.0:
   ├   - OSI approved
   ├   - FSF Free/Libre
   ├   - Copyleft
   ├ dwrote v0.11.5
     └── zed-font-kit v0.14.1-zed
         └── gpui-pre-apple v0.3.12
             ├── gpui-pre-ios v0.3.12
             │   └── gpui-pre-platform v0.3.12
             │       └── tempest v0.1.0
             └── gpui-pre-macos v0.3.12
                 └── gpui-pre-platform v0.3.12 (*)

licenses FAILED
```

The command exited 4. This is a new licence stop, not a build or window
failure. The two new crates have not been approved:

| Crate | Version | Licence | Role |
|---|---|---|---|
| cbindgen | 0.28.0 | MPL-2.0 | Build dependency of gpui-pre-apple on macOS/iOS |
| dwrote | 0.11.5 | MPL-2.0 | Windows-only dependency of zed-font-kit; present in the all-target gate graph |

Sources are the published registry manifests and permissive GPUI platform
API sources, without copying any implementation:
[gpui-pre-platform](https://crates.io/crates/gpui-pre-platform/0.3.12),
[cbindgen](https://crates.io/crates/cbindgen/0.28.0),
[dwrote](https://crates.io/crates/dwrote/0.11.5).

## Inverse trees

```text
$ cargo tree -i cbindgen --target all
cbindgen v0.28.0
[build-dependencies]
└── gpui-pre-apple v0.3.12
    ├── gpui-pre-ios v0.3.12
    │   └── gpui-pre-platform v0.3.12
    │       └── tempest v0.1.0 (<repo>/crates/tempest)
    └── gpui-pre-macos v0.3.12
        └── gpui-pre-platform v0.3.12 (*)
[exit 0]
```

```text
$ cargo tree -i cbindgen --target aarch64-apple-darwin
cbindgen v0.28.0
[build-dependencies]
└── gpui-pre-apple v0.3.12
    └── gpui-pre-macos v0.3.12
        └── gpui-pre-platform v0.3.12
            └── tempest v0.1.0 (<repo>/crates/tempest)
[exit 0]
```

```text
$ cargo tree -i dwrote --target all
dwrote v0.11.5
└── zed-font-kit v0.14.1-zed
    └── gpui-pre-apple v0.3.12
        ├── gpui-pre-ios v0.3.12
        │   └── gpui-pre-platform v0.3.12
        │       └── tempest v0.1.0 (<repo>/crates/tempest)
        └── gpui-pre-macos v0.3.12
            └── gpui-pre-platform v0.3.12 (*)
[exit 0]
```

```text
$ cargo tree -i dwrote --target aarch64-apple-darwin
warning: nothing to print.

To find dependencies that require specific target platforms, try to use option `--target all` first, and then narrow your search scope accordingly.
[exit 0]
```

```text
$ cargo tree -i tree-sitter --target all
tree-sitter v0.27.2
[dev-dependencies]
└── tempest-syntax v0.1.0 (<repo>/crates/tempest-syntax)
[exit 0]
```

```text
$ cargo tree -i tree-sitter --target aarch64-apple-darwin
tree-sitter v0.27.2
[dev-dependencies]
└── tempest-syntax v0.1.0 (<repo>/crates/tempest-syntax)
[exit 0]
```

## State and alternatives

No further allowlist, exception, skip, feature workaround or target-policy
change was made. All four candidate dependency files were restored byte for
byte. The committed workspace has no GPUI dependencies and still builds,
tests and passes its licence gate. The rejected candidate files are retained
locally under `target/evidence/resume/platform-rejected__*`.

A user decision is required before resuming:

1. Review cbindgen 0.28.0 and dwrote 0.11.5 separately and explicitly approve or
   reject narrowly scoped exceptions. This does not imply general MPL approval.
2. Explicitly scope the licence gate to the shipping macOS target. The target
   tree proves that this removes dwrote from that target; cbindgen still needs
   its own decision. The current all-target gate was not changed.
3. Request a dependency/build-path revision that removes the unapproved crates.
   Its compatibility and effort are unverified; no replacement or older pin was
   tried. The build-failure git fallback is not authorised for a licence stop.

The GUI has not been compiled or opened. Runtime probes, fixture work, design
work and captures remain unverified; no screenshot or performance figure exists.

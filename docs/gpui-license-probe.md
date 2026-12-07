# Dependency license probe

Fogbow was formerly named Tempest.

Historical result from the first dispatch. For the approved narrow policy and
the subsequent native-platform rejection, see
[the resumed probe](gpui-platform-license-probe.md).

The foundation dispatch stopped before building or opening the GUI.
The candidate was gpui-component `=0.10.0` with no optional features and
its exact required gpui-pre `=0.3.12` (aliased as `gpui`, direct default
features disabled). gpui-component itself enables gpui's defaults through
its published dependency. The candidate was resolved with the existing
tree-sitter 0.27.2 grammar spike in the workspace.

The published component manifest declares `[dependencies.gpui]`,
`package = "gpui-pre"`, `version = "=0.3.12"`.
Sources: <https://crates.io/crates/gpui-component/0.10.0> and
<https://docs.rs/crate/gpui-component/0.10.0/source/Cargo.toml>.

The license gate ran before compilation to avoid building dependencies that
had not passed the mandatory allowlist. It rejected four packages:

| Package | Version | License |
|---|---|---|
| enum-iterator | 2.3.0 | 0BSD |
| enum-iterator-derive | 1.5.0 | 0BSD |
| notify | 8.2.2 | CC0-1.0 |
| option-ext | 0.2.0 | MPL-2.0 |

No allowlist, exception or skip was changed. The four candidate dependency
files were restored byte for byte to the last passing revision. The checked-in
workspace therefore does not include gpui or gpui-component. The candidate's
build, window, primitives, timing and memory are unverified. A fallback was
not attempted: this is a license rejection, not a build failure.

## Exact rejected gate output

Recorded paths are shortened: `<repo>` is the checkout and `~` is the home directory.

```text
$ cargo deny check licenses
error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/enum-iterator-2.3.0/Cargo.toml:34:12
   │
34 │ license = "0BSD"
   │            ━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ 0BSD - BSD Zero Clause License:
   ├   - OSI approved
   ├ enum-iterator v2.3.0
     └── gpui-component v0.10.0
         └── tempest-ui v0.1.0
             └── tempest v0.1.0

error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/enum-iterator-derive-1.5.0/Cargo.toml:34:12
   │
34 │ license = "0BSD"
   │            ━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ 0BSD - BSD Zero Clause License:
   ├   - OSI approved
   ├ enum-iterator-derive v1.5.0
     └── enum-iterator v2.3.0
         └── gpui-component v0.10.0
             └── tempest-ui v0.1.0
                 └── tempest v0.1.0

error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/notify-8.2.2/Cargo.toml:39:12
   │
39 │ license = "CC0-1.0"
   │            ━━━━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ CC0-1.0 - Creative Commons Zero v1.0 Universal:
   ├   - FSF Free/Libre
   ├ notify v8.2.2
     └── gpui-component v0.10.0
         └── tempest-ui v0.1.0
             └── tempest v0.1.0

error[rejected]: failed to satisfy license requirements
   ┌─ ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/option-ext-0.2.0/Cargo.toml:21:12
   │
21 │ license = "MPL-2.0"
   │            ━━━━━━━
   │            │
   │            rejected: license is not explicitly allowed
   │
   ├ MPL-2.0 - Mozilla Public License 2.0:
   ├   - OSI approved
   ├   - FSF Free/Libre
   ├   - Copyleft
   ├ option-ext v0.2.0
     └── dirs-sys v0.5.0
         └── dirs v6.0.0
             └── shellexpand v3.1.2
                 └── rust-embed-impl v8.14.0
                     └── rust-embed v8.14.0
                         └── gpui-kit-assets v0.10.0
                             └── gpui-component v0.10.0
                                 └── tempest-ui v0.1.0
                                     └── tempest v0.1.0

licenses FAILED

[exit 4]
```

## Inverse dependency trees from the rejected graph

```text
$ cargo tree -i enum-iterator
enum-iterator v2.3.0
└── gpui-component v0.10.0
    └── tempest-ui v0.1.0 (<repo>/crates/tempest-ui)
        └── tempest v0.1.0 (<repo>/crates/tempest)
[exit 0]
```

```text
$ cargo tree -i enum-iterator-derive
enum-iterator-derive v1.5.0 (proc-macro)
└── enum-iterator v2.3.0
    └── gpui-component v0.10.0
        └── tempest-ui v0.1.0 (<repo>/crates/tempest-ui)
            └── tempest v0.1.0 (<repo>/crates/tempest)
[exit 0]
```

```text
$ cargo tree -i notify
notify v8.2.2
└── gpui-component v0.10.0
    └── tempest-ui v0.1.0 (<repo>/crates/tempest-ui)
        └── tempest v0.1.0 (<repo>/crates/tempest)
[exit 0]
```

```text
$ cargo tree -i option-ext
option-ext v0.2.0
└── dirs-sys v0.5.0
    └── dirs v6.0.0
        └── shellexpand v3.1.2
            └── rust-embed-impl v8.14.0 (proc-macro)
                └── rust-embed v8.14.0
                    └── gpui-kit-assets v0.10.0
                        └── gpui-component v0.10.0
                            └── tempest-ui v0.1.0 (<repo>/crates/tempest-ui)
                                └── tempest v0.1.0 (<repo>/crates/tempest)
[exit 0]
```

```text
$ cargo tree -i tree-sitter
tree-sitter v0.27.2
[dev-dependencies]
└── tempest-syntax v0.1.0 (<repo>/crates/tempest-syntax)
[exit 0]
```

## Alternatives requiring a user decision

1. Review the two 0BSD packages, the CC0 package and the MPL package separately.
   Explicit approval must come from the user, and the coordinator must define the
   permitted license-policy change before a resumed implementation can use them.
   This worker has no authorization to edit the allowlist or add exceptions.
2. Keep the allowlist unchanged and authorize an upstream dependency/feature
   change that removes every rejected package. This needs a separate source and
   behavior audit; its implementation cost is not established here.
3. Ask for a revised toolkit/dependency plan. A toolkit switch is outside this
   dispatch, and the build-failure fallback is not automatically authorized by a
   license rejection.

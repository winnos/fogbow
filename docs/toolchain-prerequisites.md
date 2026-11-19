# Toolchain prerequisites

Checked on 2026-11-18 in `feature/rust-ide-foundation`, starting from
`299bff8a7d80fa83043f8eb09a96337e35a7fefd` with a clean worktree.

`rustup update stable` exited 0 and updated rustc from 1.89.0 to 1.100.0.
`cargo install cargo-deny` exited 0, installing cargo-deny 0.21.0.
No npm packages or Xcode components were installed.

```text
$ rustc --version
rustc 1.100.0 (0ef1bc386 2026-11-09)
$ cargo --version
cargo 1.100.0 (3acc79c0c 2026-11-05)
$ cargo deny --version
cargo-deny 0.21.0
$ xcrun -sdk macosx metal --version
Apple metal version 32023.922 (metalfe-32023.922.4)
Target: air64-apple-darwin25.6.0
Thread model: posix
InstalledDir: /private/var/run/com.apple.security.cryptexd/mnt/com.apple.MobileAsset.MetalToolchain-v27.2.47.0.dv6925/Metal.xctoolchain/usr/metal/current/bin
```

All four commands exited 0. Xcode is 27.2, build 27B52, selected at
`/Applications/Xcode.app/Contents/Developer`. Rustup is 1.29.3.

Machine: MacBookPro18,4, Apple M1 Max (32 GPU cores), macOS 26.6.2,
build 25G83. `system_profiler SPDisplaysDataType` reported:

| Active display | Resolution | Refresh rate | Main |
|---|---|---|---|
| GIGABYTE G24F | 1920×1080 | 60.00 Hz | yes |
| DELL P2419H | 1920×1080 | 60.00 Hz | no |

Both displays are online and unmirrored. The built-in panel was not listed
as active. The GIGABYTE's current reading differs from the plan's previous
100 Hz reading. The historical measurement display was pending user choice at this step.
The final measurement record uses DELL P2425H main at 100 Hz; see
[the measurement guide](performance-measurement.md).

Node is v22.23.3; npm is 10.9.9; Git is 2.50.0. No gpui pin or shader
feature has been selected at this prerequisite stage.

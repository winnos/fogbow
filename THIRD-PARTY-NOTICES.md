# Third-party notices

Tempest is licensed MIT OR Apache-2.0. Dependencies retain their own licences.
The following unmodified crates are transitive dependencies of gpui-component
0.10.0 or gpui-pre-platform 0.3.12 and have narrowly approved exceptions in `deny.toml`:

| Crate | Version | Licence | Source |
|---|---|---|---|
| notify | 8.2.2 | CC0-1.0 | https://crates.io/crates/notify/8.2.2 and https://github.com/notify-rs/notify |
| option-ext | 0.2.0 | MPL-2.0 | https://crates.io/crates/option-ext/0.2.0 and https://github.com/soc/option-ext |
| cbindgen | 0.28.0 | MPL-2.0 | https://crates.io/crates/cbindgen/0.28.0 and https://github.com/mozilla/cbindgen |
| dwrote | 0.11.5 | MPL-2.0 | https://crates.io/crates/dwrote/0.11.5 and https://github.com/servo/dwrote-rs |

The source of option-ext 0.2.0 is available from crates.io, including the
[complete source archive](https://crates.io/api/v1/crates/option-ext/0.2.0/download).
Its MPL-covered files are used unmodified; no files from these crates are copied
into Tempest's source tree. The MPL-2.0 licence text is included in the published
crate source. notify's CC0-1.0 text is also in its published source archive.

cbindgen 0.28.0 is a build dependency of gpui-pre-apple and is not linked into
the application. dwrote 0.11.5 is a Windows-only dependency of zed-font-kit and
is not compiled on macOS. Their MPL-covered files are used unmodified, and no
files are copied into Tempest's source tree. Complete source and MPL-2.0 text
are available in the published crates.io archives:
[cbindgen](https://crates.io/api/v1/crates/cbindgen/0.28.0/download) and
[dwrote](https://crates.io/api/v1/crates/dwrote/0.11.5/download).

0BSD is allowed generally; this covers enum-iterator 2.3.0 and
enum-iterator-derive 1.5.0 in the gpui-component dependency graph. CC0-1.0 and
MPL-2.0 are not generally allowed: the exceptions above apply only to the named
crate versions. Any other off-allowlist dependency requires a new review.

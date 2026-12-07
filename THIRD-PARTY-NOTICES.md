# Third-party notices

Tempest is licensed MIT OR Apache-2.0. Dependencies retain their own licences.
The following unmodified crates have narrowly approved exceptions in `deny.toml`:

| Crate | Version | Licence | Source |
|---|---|---|---|
| notify | 8.2.2 | CC0-1.0 | https://crates.io/crates/notify/8.2.2 and https://github.com/notify-rs/notify |
| option-ext | 0.2.0 | MPL-2.0 | https://crates.io/crates/option-ext/0.2.0 and https://github.com/soc/option-ext |
| cbindgen | 0.28.0 | MPL-2.0 | https://crates.io/crates/cbindgen/0.28.0 and https://github.com/mozilla/cbindgen |
| dwrote | 0.11.5 | MPL-2.0 | https://crates.io/crates/dwrote/0.11.5 and https://github.com/servo/dwrote-rs |
| webpki-roots | 1.0.12 | CDLA-Permissive-2.0 | https://crates.io/crates/webpki-roots/1.0.12 |

webpki-roots contains only certificate data, and Tempest uses platform roots at runtime.
The certificate data is distributed with the
[full CDLA-Permissive-2.0 agreement](docs/licenses/CDLA-Permissive-2.0.md).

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

## Major runtime dependencies

The versions below are pinned by the workspace and Cargo.lock; consult each
published source archive for its complete licence text and transitive notices.
No dependency licence is replaced by Tempest's own licence.

| Dependency | Direct version | Licence | Source |
|---|---|---|---|
| gpui-pre / gpui-pre-platform | 0.3.12 | Apache-2.0 | [gpui-pre](https://crates.io/crates/gpui-pre/0.3.12), [platform](https://crates.io/crates/gpui-pre-platform/0.3.12) |
| gpui-component | 0.10.0 | Apache-2.0 | [source](https://crates.io/crates/gpui-component/0.10.0) |
| Ropey | 1.6.1 | MIT | [source](https://crates.io/crates/ropey/1.6.1) |
| regex | 1.13.1 | MIT OR Apache-2.0 | [source](https://crates.io/crates/regex/1.13.1) |
| tree-sitter | 0.27.2 | MIT | [source](https://crates.io/crates/tree-sitter/0.27.2) |
| tree-sitter-typescript | 0.23.2 | MIT | [source](https://crates.io/crates/tree-sitter-typescript/0.23.2) |
| tree-sitter-javascript | 0.25.0 | MIT | [source](https://crates.io/crates/tree-sitter-javascript/0.25.0) |
| tree-sitter-json | 0.24.8 | MIT | [source](https://crates.io/crates/tree-sitter-json/0.24.8) |
| tree-sitter-css | 0.25.0 | MIT | [source](https://crates.io/crates/tree-sitter-css/0.25.0) |
| tree-sitter-html | 0.23.2 | MIT | [source](https://crates.io/crates/tree-sitter-html/0.23.2) |
| tree-sitter-scss | 1.0.0 | MIT | [source](https://crates.io/crates/tree-sitter-scss/1.0.0) |
| tree-sitter-less | 1.0.0 | MIT | [source](https://crates.io/crates/tree-sitter-less/1.0.0) |
| tree-sitter-python | 0.25.0 | MIT | [source](https://crates.io/crates/tree-sitter-python/0.25.0) |
| tree-sitter-toml-ng | 0.7.0 | MIT | [source](https://crates.io/crates/tree-sitter-toml-ng/0.7.0) |
| tree-sitter-yaml | 0.7.2 | MIT | [source](https://crates.io/crates/tree-sitter-yaml/0.7.2) |
| tree-sitter-md | 0.5.4 | MIT | [source](https://crates.io/crates/tree-sitter-md/0.5.4) |
| tree-sitter-rust | 0.24.2 | MIT | [source](https://crates.io/crates/tree-sitter-rust/0.24.2) |
| Tokio | 1.54.1 | MIT | [source](https://crates.io/crates/tokio/1.54.1) |
| ureq | 3.5.1 | MIT OR Apache-2.0 | [source](https://crates.io/api/v1/crates/ureq/3.5.1/download) |
| rustls | 0.23.46 | Apache-2.0 OR ISC OR MIT | [source](https://crates.io/api/v1/crates/rustls/0.23.46/download) |
| rustls-native-certs | 0.8.5 | Apache-2.0 OR ISC OR MIT | [source](https://crates.io/api/v1/crates/rustls-native-certs/0.8.5/download) |
| nodejs-semver | 7.0.0 | Apache-2.0 | [source](https://crates.io/api/v1/crates/nodejs-semver/7.0.0/download) |
| globset | 0.4.21 | Unlicense OR MIT | [source](https://crates.io/api/v1/crates/globset/0.4.21/download) |
| markdown | 1.0.0 | MIT | [source](https://crates.io/crates/markdown/1.0.0) |
| objc2 / objc2-foundation | 0.6.5 / 0.3.2 | MIT | [objc2](https://crates.io/crates/objc2/0.6.5), [Foundation](https://crates.io/crates/objc2-foundation/0.3.2) |
| alacritty_terminal | 0.26.0 | Apache-2.0 | [source](https://crates.io/crates/alacritty_terminal/0.26.0) |

The toolkit also brings Ropey 2.0.0-beta.1 (MIT OR Apache-2.0).
The Markdown highlight query in `crates/tempest-syntax/src/markdown.scm` follows
the structure of the tree-sitter-md 0.5.4 highlight query, which credits
nvim-treesitter. The crate's `Cargo.toml` lists MDeiml as the author and
`MIT` as the SPDX license identifier.
The exceptions listed above remain exact-version exceptions; this inventory
adds no allowlist entry or exception. No Zed GPL editor source is copied into
Tempest. The permitted toolkit crates keep their own Apache-2.0 licences.

## Bundled fonts and icons

IBM Plex Mono 1.1.0 complete TTFs (regular, italic and semibold) are bundled
unmodified under SIL OFL-1.1, with the upstream licence text. Lucide Static
1.74.0 SVGs are ISC/MIT; the recorded SVG change is stroke width 2 to 1.5.
The full source URLs, upstream revision, per-file hashes, licence texts and
changes are in [the bundled asset manifest](crates/tempest-ui/assets/README.md).
The font's reserved name and licence remain with the font; it is not relicensed
under Tempest's MIT OR Apache-2.0 terms.

The Tempest mark, wordmark and app icon are original project artwork covered
by MIT OR Apache-2.0 and generated by `scripts/make-brand.py`. The bundle script
rasterizes the app icon with macOS system tools `sips` and `iconutil`, which
remain part of macOS.

## JSON-Schema-Test-Suite

The [JSON Schema Test Suite](https://github.com/json-schema-org/JSON-Schema-Test-Suite)
validation fixtures at commit `e2a68a15cd490750fd6b95e604e4054d7d978d1f` are MIT-licensed
and used only as offline test data. They are excluded from the linked application.
See the [MIT licence](crates/tempest-json/tests/suite/LICENSE) and
[file provenance](crates/tempest-json/tests/suite/PROVENANCE.md).

## Bundled JSON schemas

The offline catalogue distributes package.json, tsconfig.json, jsconfig.json,
eslintrc.json, prettierrc.json, partial-eslint-plugins.json and babelrc.json from
[SchemaStore/schemastore](https://github.com/SchemaStore/schemastore) at commit
`d4e0bf0bc80630e48840338fa808edab91ae7537`. The files are licensed under Apache-2.0.
See the [upstream Apache-2.0 licence and NOTICE](docs/licenses/Apache-2.0.md)
and the [per-file provenance](crates/tempest-json/schemas/PROVENANCE.md).

# Bundled SchemaStore provenance

Fogbow was formerly named Tempest.

Upstream is [SchemaStore/schemastore](https://github.com/SchemaStore/schemastore).
Each schema is a regular file checked into `src/schemas/json/` at the pinned commit.
The root Apache-2.0 licence covers these files. The pinned tree also ships a root NOTICE.
Both originals are reproduced in [the licence and notice](../../../docs/licenses/Apache-2.0.md).

`partial-eslint-plugins.json` is a checked-in SchemaStore schema used by `eslintrc.json`.
Its comment credits the source generator.

| File | Upstream path | Commit | SHA-256 | Licence |
| --- | --- | --- | --- | --- |
| `eslintrc.json` | `src/schemas/json/eslintrc.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `2e7bf9df71bef201db128b6287c9d8b89bad4e7f8aa839d224e9c42141bb4e09` | Apache-2.0 |
| `jsconfig.json` | `src/schemas/json/jsconfig.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `586309622e0a5651303183e893f3bcee46192f27f0817ad78d0b2ae6e04c0e38` | Apache-2.0 |
| `package.json` | `src/schemas/json/package.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `49b18d1292dff6b5ab88f083f6070ad9701deec69dacd2dee58571c6493c918c` | Apache-2.0 |
| `partial-eslint-plugins.json` | `src/schemas/json/partial-eslint-plugins.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `64cb0d70799fccd67e24ae1befd7643a4808c78e383f361b820932aa80a5cf16` | Apache-2.0 |
| `prettierrc.json` | `src/schemas/json/prettierrc.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `a5f9c7ed250e12c1b5fb7f0a2ae1b03e064513b40be96688cd2517925f42a6f0` | Apache-2.0 |
| `tsconfig.json` | `src/schemas/json/tsconfig.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `71ad60f305bfc680085c45e4b2fe2bad01dd8a9994ac7eb55f10b53dc37209bc` | Apache-2.0 |
| `babelrc.json` | `src/schemas/json/babelrc.json` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `cffaa36ce6f361d8ff9f1d302cc8c2ed667c349242ffcee7879116072d6d7e02` | Apache-2.0 |
| `vscode-launch.json` | Written in this repository | — | `35a8c47c2a0b34a01b74b8d009b0dd6909a4547c1cee1d1664ed316663df4e51` | MIT OR Apache-2.0 |
| `vscode-tasks.json` | Written in this repository | — | `9d7c785d43586cdd5dde0c7a40f451f83d193d8682b0b07da88429f486c7d461` | MIT OR Apache-2.0 |
| `vscode-extensions.json` | Written in this repository | — | `73e23861dbbff98b06a2973f907f78640d688c2440f6feaba79135a96b745c4a` | MIT OR Apache-2.0 |

The last two hashes cover the respective upstream byte sequences in the combined document.

| Licence document section | Upstream path | Commit | SHA-256 | Licence |
| --- | --- | --- | --- | --- |
| `Apache-2.0.md#license` | `LICENSE` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30` | Apache-2.0 |
| `Apache-2.0.md#schemastore-notice` | `NOTICE` | `d4e0bf0bc80630e48840338fa808edab91ae7537` | `8ef971b09c8988fab0872f534432611ba90611ed93da61cb9cf2722c69a570ef` | Apache-2.0 |

The Babel schema is an unmodified copy of the [pinned upstream file](https://raw.githubusercontent.com/SchemaStore/schemastore/d4e0bf0bc80630e48840338fa808edab91ae7537/src/schemas/json/babelrc.json).

The three VS Code schemas are original Tempest schemas. Their fields follow
the published format references for [debug configurations](https://code.visualstudio.com/docs/debugtest/debugging-configuration),
[tasks](https://code.visualstudio.com/docs/reference/tasks-appendix) and
[extension recommendations](https://code.visualstudio.com/docs/configure/extensions/extension-marketplace#_workspace-recommended-extensions).

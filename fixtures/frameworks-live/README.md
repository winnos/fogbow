# Framework server contract fixtures

Run `./prepare.sh` to install the exact lockfile versions and populate the local npm cache. The script requires 12.5 GiB free and contacts the public npm registry. Default tests use the committed samples and fake server. The installed servers are for explicit contract tests.

| Fixture | Direct package | Version | License |
|---|---|---|---|
| Vue | `@vue/language-server` | 3.3.14 | MIT |
| Vue | `@vue/typescript-plugin` | 3.3.14 | MIT |
| Vue | `vue` | 3.5.46 | MIT |
| Vue | `typescript` | 5.9.3 | Apache-2.0 |
| Vue | `typescript-language-server` | 6.1.0 | Apache-2.0 |
| Angular | `@angular/language-server` | 22.3.2 | MIT |
| Angular | `@angular/language-service` | 22.3.2 | MIT |
| Angular | `@angular/core` | 22.3.2 | MIT |
| Angular | `@angular/compiler` | 22.3.2 | MIT |
| Angular | `typescript` | 6.0.3 | Apache-2.0 |
| Svelte | `svelte-language-server` | 0.18.8 | MIT |
| Svelte | `svelte` | 5.60.0 | MIT |

## Verified contracts

| Probe | Outcome |
|---|---|
| P0 | P0 passed on tree-sitter 0.27.2. TypeScript, TSX, JavaScript, CSS, SCSS and Less included ranges produce document-coordinate nodes and spans. Incremental reparses after a preceding newline insertion match fresh parses. |

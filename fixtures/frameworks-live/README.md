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
| P1 | Vue 3.3.14 sent `[[1,"_vue:projectInfo",{"file":"<project>/src/App.vue","needFileNameList":false}]]` on `tsserver/request`. `[[id,null]]` on `tsserver/response` unblocked completion. The next hover did not re-ask `_vue:projectInfo`, but reissued `_vue:getComponentNames` and `_vue:getElementNames` with positional array arguments. Initialization succeeded with `typescript.tsdk` set to `<project>/node_modules/typescript/lib` and the CLI `--tsdk` pointing to that directory. It also initialized without either SDK option, using the installed TypeScript. |
| P2 | ngserver 22.3.2 started beside TypeScript Language Server 6.1.0 with `--stdio --tsProbeLocations <project>/node_modules --ngProbeLocations <project>/node_modules`. Both used TypeScript 6.0.3. TypeScript published TS2322 and TS6133 on the plain TypeScript line. ngserver published only ngtsc 2339 on the missing inline-template property and did not duplicate TS2322. The primary ngserver route stands without a duplicate filter. |
| P3 | TypeScript Language Server 6.1.0 with TypeScript 5.9.3 accepted `@vue/typescript-plugin` 3.3.14 with `languages: ["vue"]`. After `didOpen` with `languageId: "vue"`, `typescript.tsserverRequest` returned a successful `_vue:projectInfo` response with `body.configFileName` pointing to the fixture tsconfig. Script completion returned `toUpperCase` and publishDiagnostics included TS2322 for the injected type error. |
| P4 | The prepared npm cache used `make-fetch-happen:request-cache:https://registry.npmjs.org/@vue%2flanguage-server`. Its bucket is `index-v5/cf/f4/7580b1f39221a4a259a0ce89dc1214a35f3baa1099c72f2f88cb9bed8b23`, split after the first two and the next two hex digits of the key SHA-256. The two matching records had SHA-1 line checksums and SHA-512 content integrity, and the cached body was JSON. |

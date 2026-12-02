# Tempest web fixtures

Run `fixtures/web-sample/prepare.sh` from the repository root. It uses npm to install the three
locked projects locally and Python 3 to generate the ignored sample files under `perf/`. Node.js
22.23.3 and npm 10.9.9 were used to verify these pins.

After preparation, run the probes offline from the repository root. `--nocapture` shows the
observations and the skip message when a fixture is unprepared.

```sh
cargo test --offline -p tempest-lsp --test web-fixture-contracts -- --nocapture
cargo test --offline -p tempest-format --test stylelint-contracts -- --nocapture
```

| Project | Direct package | Version | License |
|---|---|---|---|
| `web-sample` | `vscode-langservers-extracted` (CSS and HTML servers) | `4.10.0` | MIT |
| `web-sample` | `stylelint` | `16.26.1` | MIT |
| `web-sample` | `stylelint-config-standard` | `39.0.1` | MIT |
| `web-sample` | `postcss-scss` | `4.0.9` | MIT |
| `tailwind-v3`, `tailwind-v4` | `@tailwindcss/language-server` | `0.16.0` | MIT |
| `tailwind-v3`, `tailwind-v4` | `@tailwindcss/typography` | `0.5.20` | MIT |
| `tailwind-v3` | `tailwindcss` | `3.4.19` | MIT |
| `tailwind-v4` | `tailwindcss` | `4.3.5` | MIT |

## Verified contracts

| Probe | Observed contract |
|---|---|
| Q2 · Tailwind static capabilities | v3 and v4 both return `hoverProvider: true`, `colorProvider: true`, `codeActionProvider: true` and `completionProvider.resolveProvider: true`. The ordered `triggerCharacters` array is ``["\"","'","`"," ",".","(","[","]","!","/","-",":"]``. |
| Q3 · Tailwind hover | Hover distinguished CSS-producing classes from the typo in these cases. In both fixtures, `flex`, `w-[3px]`, `md:hover:bg-red-500`, `bg-red-500/50` and `prose` return generated CSS, and `bg-gren-500` returns `null`. v4 `p-13` returns generated padding CSS. The v3 document outside `content` also returns CSS for `flex` and `null` for `bg-gren-500`. The network-denied run measured 50 unique hovers at 67.175 ms (v3) and 54.991 ms (v4), both under the one-second ceiling. |
| Q4 · Tailwind dark marker | Bare `dark` returns `null` under v3 `darkMode: "class"`. |
| Q5 · Tailwind completion colour | For `bg-red-500` the colour-kind item (`kind: 16`) has plain-string hex `documentation`. v3 returns `"#ef4444"` and v4 returns `"#fb2c36"`. The v4 hover CSS includes an `oklch()` comment. |
| Q6 · Tailwind project version | `@/tailwindCSS/getProject` takes `{"uri": "<document URI>"}` and returns `{"version":"3.4.19"}` in v3 or `{"version":"4.3.5"}` in v4. |
| Q7 · Stylelint edit info and SCSS errors | `computeEditInfo: true` on `styles/app.css` yields `fix: {"text":"9","range":[22,26]}` on the `color-hex-length` warning. Applying that half-open range turns `#6699ff` into `#69f` and clears that warning. With `code`, `codeFilename` and `fix: true`, `code` contains the fixed CSS and deprecated `output` contains identical CSS. SCSS without `customSyntax` resolves with both result levels `errored: true`, `parseErrors: []`, and `warnings: [{"line":3,"column":4,"endLine":3,"endColumn":8,"rule":"CssSyntaxError","severity":"error","text":"Unknown word SCSS (CssSyntaxError)"}]`. With the fixture's `postcss-scss` override, the syntax warning is absent. |
| Q8 · Tailwind config and theme edits | Both projects emit `@/tailwindCSS/projectInitialized` at startup. After an explicit `workspace/didChangeWatchedFiles` for the v3 configuration or v4 `@theme` edit, `bg-brand` changes from `null` to CSS containing `#123456`. Neither server emits a custom `@/tailwindCSS/` notification by the time the new hover result arrives. |
| Q1 · Web grammars | Tree-sitter 0.27.2 accepts ABIs 13–15. CSS 0.25.0 loads at ABI 15. SCSS 1.0.0, Less 1.0.0, and HTML 0.23.2 load at ABI 14. Each grammar parses its sample without errors and compiles its registered highlight query. |

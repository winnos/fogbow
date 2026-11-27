# Tempest TypeScript fixture

Run `./prepare.sh` locally. Dependencies are exact-pinned in package.json and package-lock.json; no global tools are installed. Generated performance files and stress entries are ignored. Every manual editor check uses a fresh copy with spaces and Vietnamese letters in its path.

`src/session/store.ts` keeps the approved mock CODE excerpt as its exact 1253-byte prefix. Six appended lines complete the truncated method/class without changing the visible excerpt. This reconciles the mock with real server diagnostics: pinned TypeScript reports only 6133 on line 6 and 2322 on line 22. The fixture integration test checks the prefix and both real diagnostics; run the local preparation script before workspace tests. Additional root files, `src/environment.d.ts`, `src/util/log.ts`, and `src/components/session-view.tsx` support fixture checks and differ from the illustrative mock tree.

`prepare.sh` also installs the separate [flat](../eslint-flat) and
[legacy](../eslint-legacy) ESLint fixtures. Keep ESLint configuration in those
fixtures to preserve the TypeScript scene's exact diagnostic codes.

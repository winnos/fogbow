# Audit output fixtures

These offline fixtures use invented package names and advisory text. The provenance column records how each output shape was established. No fixture was captured from a registry run.

| Fixture | Manager version | Provenance |
| --- | --- | --- |
| `npm/clean.json` | 11.3.0 | checked against source |
| `npm/cycle.json` | 11.3.0 | checked against source |
| `npm/error.json` | 11.3.0 | checked against source |
| `npm/findings.json` | 11.3.0 | checked against source |
| `npm/legacy.json` | 6.14.18 | documented, not captured |
| `npm/malformed.json` | 11.3.0 | documented, not captured (deliberately truncated) |
| `pnpm/clean.json` | 12.23.0 | documented, not captured |
| `pnpm/error.json` | 12.23.0 | documented, not captured |
| `pnpm/findings.json` | 12.23.0 | documented, not captured |
| `pnpm/malformed.json` | 12.23.0 | documented, not captured (deliberately truncated) |
| `pnpm/workspace.json` | 12.23.0 | documented, not captured |
| `yarn-berry/clean.jsonl` | 4.12.0 | checked against source |
| `yarn-berry/error.jsonl` | 4.12.0 | checked against source |
| `yarn-berry/findings.jsonl` | 4.12.0 | checked against source |
| `yarn-berry/info-cycle.jsonl` | 4.12.0 | checked against source |
| `yarn-berry/info-malformed.jsonl` | 4.12.0 | documented, not captured (deliberately truncated) |
| `yarn-berry/info.jsonl` | 4.12.0 | checked against source |
| `yarn-berry/malformed.jsonl` | 4.12.0 | documented, not captured (deliberately truncated) |
| `yarn-classic/clean.jsonl` | 1.22.22 | checked against source |
| `yarn-classic/error.jsonl` | 1.22.22 | checked against source |
| `yarn-classic/findings.jsonl` | 1.22.22 | checked against source |
| `yarn-classic/malformed.jsonl` | 1.22.22 | documented, not captured (deliberately truncated) |

- npm 11.3.0 shapes follow the installed `@npmcli/arborist` report and vulnerability serializers and the npm error formatter. The npm 6 advisory-list shape follows the [npm audit report documentation](https://docs.npmjs.com/about-audit-reports/).
- pnpm follows the [audit documentation](https://pnpm.io/cli/audit) and the upstream [workspace dependency path example](https://github.com/pnpm/pnpm/pull/15602). The error envelope and the workspace output still need real captures.
- Yarn Classic follows `JSONReporter.auditAdvisory`, `auditSummary` and `error` in the installed 1.22.22 release.
- Yarn Berry follows the tree emitter, audit command, info command and stream reporter in the cached 4.12.0 `yarn.js`. The audit emits a row per advisory, and `info` emits locator rows with `{ descriptor, locator }` dependency edges. Clean and error rows follow the reporter's JSON envelope.

# Dependency audit

`tempest-audit` is the Unix backend for an explicit dependency audit request.
The caller supplies the project root, the directory containing the target
`package.json`, the per-user trust store directory, and the tool `PATH`.

The audit resolves the project root and package directory to canonical paths
and requires the package to be inside the approved root. It rechecks the
directory and reloads trust immediately before each child process, including
Yarn's version probe and graph query.

## Commands

The core uses `tempest-run` package-manager detection and runs the selected
executable with the audited package as its working directory.

| Package manager | Commands |
| --- | --- |
| npm | `npm audit --json` |
| pnpm | `pnpm audit --json` |
| Yarn Classic | `yarn audit --json` |
| Yarn Berry | `yarn npm audit --json --all --recursive`, then one `yarn info --all --recursive --json` |

The `packageManager` version selects Yarn Classic (major 0 or 1) or Yarn Berry
(major 2 and later). If the declaration lacks a usable version, the core runs
`yarn --version` once. Bun returns `AuditError::UnsupportedManager`.

The package manager contacts its configured registry. Tempest invokes it
only for the explicit request, through `tempest_process::collect`. A single
120-second deadline covers the sequence of processes, and each process has
a 64 MiB stdout cap. The process collector allows a brief termination grace
period when cleaning up a timed-out process group.

## Findings

`AuditReport` groups advisory hits by the names declared in the audited
`package.json`. The dependency entry includes its declared range and section.
If a name appears in several sections, precedence is `dependencies`,
`devDependencies`, `optionalDependencies`, then `peerDependencies`.

- npm v2 reports direct hits via `isDirect`. For transitive hits, the core
  follows `effects` and resolves string `via` references to their advisories.
- npm 6 and pnpm emit advisory lists. Yarn Classic emits the same advisory
  information as individual JSON lines. The first package in a `>`-separated
  path identifies the declaration. pnpm paths can start with the audited
  package's workspace importer ID, including its slash-escaped form.
- Yarn Berry emits an advisory tree as JSON lines. The core walks Yarn's
  resolved locators from the audited workspace and matches affected installed
  versions to reachable packages. With Yarn's default graph output, virtual
  locators can use a base package's edges when the base is present.

A mapped hit is `Direct` or `Transitive { path }`. A usable advisory without
a declaration or a reachable version remains in `unmapped`, with an
`UnmappedAdvisory` warning. If the Berry graph is unavailable, the report
retains every parsed Berry hit in `unmapped` with `GraphUnavailable`.
Unreadable Berry rows in a usable report produce `MalformedLine` warnings
with their line numbers. A report may therefore contain both mapped findings
and warnings.

Stdout determines whether an audit result is usable. A parsed report is
accepted at any exit status, including npm's findings status and Yarn
Classic's severity bitmask. Unparseable output or a manager error envelope
with an unsuccessful exit becomes `AuditError::Manager` and carries stderr.
Invalid output with a successful exit becomes `AuditError::InvalidOutput`.
An identified missing lockfile uses `AuditError::NoLockfile`.

## Fixture provenance

The [fixture inventory](../fixtures/audit/README.md) lists provenance per
file. Yarn Berry's audit and graph shapes were checked against the cached
4.12.0 release source. The pnpm workspace importer examples and npm 6
fixtures follow documented shapes. Live captures, including pnpm workspace
paths and Yarn Berry's audit and graph output, remain a follow-up. The tests
run with fake package-manager executables on an isolated `PATH`.

## Command Palette

**Check Dependencies for Vulnerabilities** asks before contacting the
configured registry. It runs the audit for the open `package.json` or the
project root in a trusted folder. The `audit_cancellable` entry point uses the
same process sequence and reaps the package manager's process group on
cancellation. Tempest cancels a running check when quitting or switching
projects.

Tempest caches the package name, vulnerable range, advisory ID and severity
for direct hits, with the check time and lockfile hash. The hover and upgrade
fix read that subset locally. [npm version hints](npm-version-hints.md#candidates-from-a-dependency-check)

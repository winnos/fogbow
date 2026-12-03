# npm version hints

`tempest-npm` reads `dependencies`, `devDependencies`, `peerDependencies`
and `optionalDependencies` in `package.json`. It reports the registry's
`latest` tag, the highest version matching a declared range or the version
for a declared tag, and the installed version when present.
It checks `node_modules` from the manifest directory up to the project root.
For a declared dist-tag, an installed version satisfies the declaration
only if it equals the version recorded for that tag in cached metadata.
The match is unknown (`satisfies: None`) when the tag version is unavailable.
An `npm:` alias looks up its target in the registry and checks installation
under the declared dependency key. Non-registry specs such as workspace,
file and Git dependencies are handled locally. [Public exports](../crates/tempest-npm/src/lib.rs)

## Network policy

Registry access is off by default. Callers opt in with `Options::network`.
`hints` returns local and cached data without waiting for the network. Stale
or missing metadata is queued on a background worker pool. Refresh completion
arrives on `updates()`, and the caller can ask for hints again.

The registry operation is a bodyless `GET <registry>/<package>` with the
slash in a scoped package name encoded as `%2f`. The lookup adds only the
package name from the manifest. Source, project paths, declared dependency
ranges and installed versions stay local. Invalid package names produce
`Unavailable(InvalidName)` before any installed lookup or request.
The core sets up to four application headers.

| Header | Value |
|---|---|
| `Accept` | `application/vnd.npm.install-v1+json` |
| `User-Agent` | `tempest` |
| `If-None-Match` | Cached ETag when available and the request has the original scheme and authority |
| `Authorization` | `Bearer <token>` only under the credential rules below |

The production transport honors ureq's system proxy environment, including
`ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY`. It requires HTTPS and
uses rustls with the ring provider and the system root store. The connect
timeout is 5 seconds and the total timeout is 10 seconds per exchange. A
response body can contain up to 32 MiB after decoding.
[Registry requests](../crates/tempest-npm/src/registry.rs) · [Transport](../crates/tempest-npm/src/ureq_transport.rs)

The exact `ureq =3.5.1` pin guards use of the `rustls-no-provider` feature and
`unversioned_rustls_crypto_provider` API. Re-check both names when updating ureq.

## Registry configuration and trust

The default registry is `https://registry.npmjs.org/`. The core reads the
caller-supplied user npmrc, typically `~/.npmrc`, regardless of folder trust.
It reads project `.npmrc` files only after checking current folder trust,
and only when the files resolve within the project. Project files override
the user file, and nearer files override farther ones on the path from the
project root to the manifest. The reader supports `registry`,
`@scope:registry`, scoped `_authToken` keys and `${VAR}` expansion through the
caller's environment lookup. A scoped registry takes precedence for its
packages. Any effective registry other than the default is marked private
and disables upgrade fixes. Version hints remain available.
[npmrc reader](../crates/tempest-npm/src/npmrc.rs)

1. A bearer token is attached only over HTTPS when its `//host/path/` key
   matches the destination authority and path prefix. The longest matching
   key wins. A matching token on an HTTP registry makes the lookup
   `Unavailable(InsecureRegistryWithToken)` before a request is sent.
2. The core handles up to five redirects and recomputes the headers at each
   hop. A token from the previous hop is sent again only if its scope matches
   the new HTTPS URL. An HTTP hop receives no token and the production
   transport refuses it.
3. `_authToken` is the supported credential form. If a matching scope contains
   `_auth`, `username`, `_password`, `certfile` or `keyfile`, the lookup returns
   `Unavailable(UnsupportedAuth)` without requesting that URL.
4. A token is held in a redacting type and kept out of the cache, diagnostics
   and update messages. The initial request URL and redirect destinations
   are refused if they contain a known token value. Request debug output
   redacts the URL.

## Cache and offline behavior

`Options::cache_dir` supplies the cache path. The intended macOS location is
`~/Library/Caches/Tempest/npm-registry/v1/`. On Unix, the core creates the
cache directory with mode `0700`. Inside it, a registry bucket uses the first
16 hex digits of the SHA-256 hash of its registry URL. The entry filename is
the package name with a scoped slash encoded as `%2f`, followed by `.json`.
Entries contain only `fetched_at`, `etag`, `versions` and `dist_tags`.

Online, an entry is `Fresh` for one hour. Older entries can be served as
`Stale` during refresh. A matching HTTP 304 advances `fetched_at` and keeps
the existing versions. With networking off or a transport failure, cached
versions of any age are returned as `Offline` with their timestamp. A cache
miss in those cases is `Missing`. Registry responses such as HTTP 404 or
401/403 can report `Unavailable`. [Cache implementation](../crates/tempest-npm/src/cache.rs)

A failed refresh can be retried on a later hint request. The delay starts
at one minute and doubles after each consecutive failure, up to one hour.
A successful refresh resets the delay. After HTTP 401 or 403, a change in
the effective bearer token for the registry URL allows an immediate retry.

## Offline sources

Live-buffer hints use the Tempest cache first, then npm's read-only
`_cacache`. npm's cache location comes from `npm_config_cache`, the user
npmrc's `cache` setting or `~/.npm`. Tempest validates the npm index and
content hashes, reads at most 32 MiB per entry and reuses parsed packument
summaries until the index changes. An unrecognized layout is a cache miss.
When `node_modules` has no version for the dependency, Tempest can show the
version recorded by the nearest npm lockfile. The lockfile supplies the
installed field, while the two metadata caches supply latest and compatible.

## Advisory-aware candidate

The local advisory store keys reports by manifest and lockfile content.
Reports expire after seven days or when the lockfile changes. Candidate
selection uses stable cached upgrades outside the recorded ranges for a
dependency flagged by that report. The candidate is omitted when the
report, usable version data or recorded ranges are absent.

## In the editor

In a project's `package.json`, a version pill shows the cached latest version
when it exceeds the highest version allowed by the declaration. Hover over the
dependency name or version for the declared range, installed and cached
versions, and the metadata source and age. A cache miss is shown in the hover.

Open **Show Context Actions** at the version to update a simple caret, tilde or
exact declaration. The fix updates the current buffer in one undo step and
keeps the operator and any `npm:` alias target. Compound ranges, wildcards,
tags, non-registry specs and private registries have no upgrade fix.

**Frameworks → npm → Check the npm registry for newer versions** enables
background refresh of version metadata. It defaults to off. Power Save Mode
pauses background lookups and requests while leaving existing pills visible.
An explicit hover can still read the local caches.

## Candidates from a dependency check

In a trusted folder, choose **Check Dependencies for Vulnerabilities** from
the Command Palette. The confirmation explains that the project's package
manager contacts the configured registry. Choose **Run** to check the open
`package.json` or the project root. The action works in Power Save Mode.

Tempest caches direct advisories from the last successful check. For flagged
dependencies, the hover can show the highest cached stable upgrade outside
the reported advisory ranges, with the qualifier “no advisories in the last
check” and the check date. If the candidate differs from the latest version
and the declaration supports a fix, the context menu offers both versions.
Candidates disappear after seven days or when the lockfile changes.

The check reports advisories for the audited dependency tree. It can miss
advisories that affect a version outside that tree. [Dependency audit](dependency-audit.md)

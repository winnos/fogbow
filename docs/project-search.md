# Project search

## Search a project

Call `search_project` on a background executor with a `SearchRequest`, a shared cancellation flag, and a sink. A request searches on-disk files beneath its root. Literal and regular-expression patterns, case sensitivity, and whole-word matching use the same `SearchQuery` as editor find. An empty pattern returns an empty `SearchSummary`.

The walker honors `.gitignore` files inside the project, skips `.git`, and leaves symbolic links out of the walk. It skips `node_modules` by default. Set `include_node_modules` to search those directories subject to the ignore rules. In a subpackage opened as the root, the walk starts there and uses ignore files within that root.

Include globs filter root-relative file paths after the ignore walk. For example, `*.ts` matches TypeScript files at any depth, and `src/**` limits results to that subtree. Exclude globs can also prune directories. An include leaves a gitignored file hidden. Invalid patterns and globs are reported as `SearchError`.

Walker threads call the sink concurrently in traversal order, which can vary between runs. A `FileMatches` event contains one root-relative path and its matches in ascending range order. Each `SearchMatch` carries an LF-normalized byte range, a zero-based line and byte column, and a first-line preview. `preview_match` indexes that preview. The sink can set the cancellation flag. In-flight events can still arrive as walker threads observe it. The summary reports cancellation, whether the match cap omitted any matches, and counts for files skipped as unreadable, binary, or oversized.

## Preview and apply replacements

Set `replace_with` on the search request to get a display preview. A literal search uses the replacement verbatim. A regex replacement supports numbered groups such as `$1`, named groups such as `${name}`, and `$$` for a literal dollar sign. The search validates the template before walking. Matched and replacement strings each use the display bound below. Check `truncated` and `replacement_truncated` for their respective cuts.

Build a `ReplaceRequest` with the query and replacement template, and pass selected ranges and the matching `FileFingerprint` in each `FileSelection`. Fingerprints identify raw bytes within the current process and are suitable for the current preview session. Call `replace_in_files` on a background executor. The function validates the selection against the current disk bytes and recomputes the replacement. A missing match or changed fingerprint gives a stale result.

A `FileReplaceResult` gives the `ReplaceOutcome` for each selection in request order. Each file is published independently by atomic rename. Paths must be relative to the root, and resolved targets must stay inside the canonical root. An in-project symbolic link is kept when its target is updated. Bytes outside selected spans keep their original line endings. Inserted newlines use the line-ending style chosen by the first newline in the file. Immediately before publishing, the write resolves the path again and compares the fingerprint of a fresh read. A concurrent write or path change can still occur between that check and the atomic rename.

Files with invalid UTF-8 are searched with lossy decoding and marked read-only. Applying a replacement to such a file returns a read-only result.

See the public exports in [tempest-project](../crates/tempest-project/src/lib.rs).

## Limits

- Search streams up to 20,000 matches across the project.
- A file above 16 MiB is skipped. Search checks the open file's length and bounds the subsequent read so growth during the read also triggers the limit.
- A NUL byte in the first 8 KiB marks a file as binary.
- Line previews and matched text each use at most 256 UTF-8 bytes. The cut stays on a character boundary.

The prepared ts-sample fixture includes a 27,337,716-byte `perf/huge.js`, a `perf/min.js` with a 4,558,509-byte line, and 5,000 files under `stress/`. The `value` run found all 5,000 stress files, skipped the oversized bundle, and kept every minified preview within 256 bytes. The `e` run reached the match cap under `perf/`.

Each trial ran the existing debug test binary on macOS 26.6.2 (arm64) under `/usr/bin/time -l`. Wall time and peak resident set size are for the test process. The disk constraint for this worktree limited timed runs to debug.

| Workload | Trial | Wall time (s) | Matches | Peak RSS (bytes) |
|---|---:|---:|---:|---:|
| `e` in `perf/**` | 1 | 0.75 | 20,000 | 59,654,144 |
| `e` in `perf/**` | 2 | 0.74 | 20,000 | 55,672,832 |
| `e` in `perf/**` | 3 | 0.74 | 20,000 | 56,442,880 |
| `value` in `stress/**`, `perf/min.js` and `perf/huge.js` | 1 | 0.23 | 7,523 | 33,357,824 |
| `value` in the same files | 2 | 0.19 | 7,523 | 33,374,208 |
| `value` in the same files | 3 | 0.20 | 7,523 | 33,603,584 |

# Project search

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

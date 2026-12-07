# Native performance measurements

Build `cargo build --release -p tempest`, then run
`scripts/perf.sh <label> [perf-open perf-tree perf-file perf-memory perf-busy perf-palette perf-carets perf-find perf-lsp perf-completion perf-fold perf-git perf-find-tree perf-replace-preview perf-usages perf-search-everywhere perf-debug-vars perf-test-tree perf-problems-tree perf-json-validate perf-debug-breakpoints perf-debug-console perf-debug-attach-picker perf-structure-nav perf-inlay perf-editor-view perf-edit-assist perf-large-untracked perf-power-save perf-git-log]`. The TypeScript workloads require the pinned,
clean TypeScript fixture. The runner records the current MAIN display and checks each
window's reported refresh interval against that display. The final record uses DELL P2425H main at 100 Hz; earlier home-display
runs used GIGABYTE G24F at 60 Hz. Targets remain 10/20 ms and 1% missed ticks. It runs each scenario
twice, reports the second run, and preserves both raw logs under
`target/perf/<label>/`; the comparison table is `target/perf/<label>.txt`.
A missed limit exits nonzero. Targets are approved data in
`scripts/perf-targets.txt`; do not adjust them to make a run pass.

Both native runners default to `target/release/tempest`. Set
`TEMPEST_PERF_BINARY` for performance runs or `TEMPEST_SHOTS_BINARY` for window
captures to select a frozen executable. Other files under `target/release/`
are refused. The runner verifies the executable's SHA-256 before and after the
set and records its resolved path and digest in the comparator header or the
`.capture.json` file. Use a fresh label for each set. Performance failures
retain the raw attempt streams and a `<label>.failed.txt` with the reason a
table could not be emitted.

The runners record inherited variable names and the values they supply to the
child. Clear inherited `TEMPEST_PERF_*` variables other than the binary
selector, `TEMPEST_PROFILE`, `Malloc*`, `DYLD_*`, `MIMALLOC_*`,
`MALLOC_CONF`, and `_RJEM_*` before using either runner.

## Native run guard

For a bounded diagnostic session, pass `--window <name> --budget-min <n>` to
every invocation. The shared ledger in `target/perf/windows/` starts at the
first preflight. A unit needs 1.5 times the longest completed unit of that
kind, or five minutes when there is no prior duration. Waiting and retries
use the same window. Every launch rechecks the main display, foreground
window, thermals, disk, load1 below 30, and at least 45 seconds of physical
idle. Load is sampled again after two minutes when high. The IOKit and
CoreGraphics HID readings must agree within two seconds.

The window-state helper targets a tick every 200 ms. It uses `posix_spawn`
for the LaunchServices `lsappinfo front` and `lsappinfo info -only pid`
queries. The helper takes `at_ns` immediately before calling `lsappinfo front`,
ahead of that tick's HID and window reads. Short `perf-open`
runs can finish between ticks. The faster queries and cadence give the
helper more chances to observe their activation. If the app exits before any
tick shows it frontmost, the runner keeps reading complete monitor ticks for
up to 400 ms and requires a tick showing the app frontmost to validate the
attempt. In the ticks read after exit, a focus or occlusion trip is tolerated
as window teardown only on the last tick, and an earlier trip invalidates the
attempt. A decrease in HID idle, a missing or stalled stream, or a closed
monitor stream (EOF) always invalidates an attempt. The runner terminates its
process group, preserves the output, and retries the entire warm/read pair
under a new label after a fresh idle period, within the window.

The runner launches the executable directly as a child process. Tempest's
normal activation call takes focus from an already frontmost app such as
Chrome. The harness uses neither a LaunchServices launch wrapper nor
measurement-only activation.

After changing the monitor, run a fresh `--guard-smoke <label> perf-tree`
before the first diagnostic invocation. A passing pair records the monitor
digest and a guard trip blocks the smoke. A target miss still appears in
the smoke's comparator table.

`--diagnostic <label> <scenario>` runs a warm/read pair with the same guard,
fixture setup and environment checks. Optional `--file`, `--memory-kind` and
`--profile` select a workload and detailed profiling. The diagnostic JSON
contains the raw read record and binary identity. Formal labels are reserved
for comparator runs.

### Language scenario budgets

`perf-lsp` starts a fresh budget for each phase. Readiness and file adoption
have 60 s, signature 30 s, usage 90 s, kept usage 15 s, file structure 30 s,
workspace symbols 30 s, and hover 30 s. The earlier 30 s shared deadline
expired after about 48 fully answered usage strokes at load1 41.56. The
usage phase alone includes 100 editor request delays, so it receives the
largest budget. The runner allows the 285 s phase total plus 15 s for process
startup, shutdown and reporting. Each attempt records the measured overhead
using the readiness-start and last-phase endpoints. These are harness
deadlines. The sample counts, submission endpoints and approved limits stay
as before.

A readiness timeout produces `NOT RUN (server readiness)` only when the
driver records incomplete readiness and the wire trace shows pending
initialization or work-done progress. A missing action or result is a
scenario failure, with the overrunning phase named in the failure line.

### Diagnostic pause points

Pass `--pause source-tabs --pause closed-tabs --inspect` on a large
`perf-memory` diagnostic to sample after the documents are ready and after
the existing close delay. `--memory-kind tree-control --pause
closed-tabs-control` expands the same tree and waits 200 ms with no open
documents. `--pause before-scroll --trace-seconds 30` attaches System Trace
before the guarded scroll starts. The runner opens a point-specific gate to
resume the app. Holds have their own 60 s watchdog and extend the scenario
deadline by the time held.

Each pause carries the app PID, its Mach RSS mark and the sample timestamp.
The app reports RSS every 500 ms while held. The runner records the start
and end of each tool, the nearest Mach sample and its time offset from
the tool, and the drift from the mark. Inspect mode runs `vmmap -summary`,
`heap -z`, and `footprint -j` in that order. Each retained summary is capped
at 5 MB. A tool error keeps its output and makes the sample
`NOT RUN (tool)`.

`TEMPEST_MEASURE=1` enables blocks 1–8 on stderr at normal application quit.
Unset means no measurement collection, journal polling, or diagnostic logger.
Coarse shell/startup spans include wall and thread CPU time. For detailed tree
row construction, layout and label spans, also set `TEMPEST_PROFILE=1`.
Detailed tracing is for diagnosis: it allocates a record per span and must be
unset for ordinary comparison batches. Both modes use the same submitted-frame
endpoint, scenarios, targets and missed-tick denominator; no timing is subtracted.
The runner supplies its process-spawn timestamp through
`TEMPEST_PROCESS_START_NS`; the app converts the initial wall-clock offset once
and then uses a monotonic clock. Direct launches without this variable start
at main entry and are not process-start gate readings.

The endpoint is the pinned toolkit's `FrameEvent::Present.present_end`, after
`Window::present` returns from the platform draw. On macOS the Metal renderer
commits its command buffer before returning on successful draw. Its early
return errors are observed through the diagnostic logger; the runner rejects
any skipped-drawable or render failure instead of counting it as submission.
This is submission, not scan-out. There is no public GPU-presented callback;
that reference metric is unavailable.

Frame time means draw start to completed submission, including submission
work. The independent missed-tick count uses consecutive display frame signals
and the window's reported refresh interval, rounding to the nearest whole tick
to avoid counting timestamp jitter as a missed tick. A pending input only joins
a frame whose draw begins after that input; decorative frames create no input
samples. The root must have rendered and reached submission before an input
can establish the interactive mark. Listings are counted at request, even if
unfinished; their background execution and UI adoption times are retained.

`perf-tree` expands `tests/baselines/reference` through normal lazy tree entry
points, sends ordinary middle-mouse input while loading, and drives the normal
scroll-offset entry point for ten seconds at 3,000 pixels per second. The
frame callback follows the display source rather than a fixed sleep loop.
RSS uses Mach task info in decimal MB. Startup stage and slow-frame phase
profiles are included in the app's final JSON for diagnosing misses. Files,
coloured-view timings, and memory marks for open tabs are added when those
behaviors exist; the empty file block is intentional before document rendering.

`perf-file` opens `checker.ts`, `perf/typescript.js`, `perf/min.js`, and `perf/huge.js` through
normal asynchronous document loading. Its open endpoint requires the first
submitted frame containing that document's text. The first two files scroll
vertically; `min.js` reveals its longest line and scrolls horizontally, all for
ten seconds at 3,000 pixels per second. The table uses the worst scenario's
p95, maximum, and missed-tick percentage rather than pooling samples.

`perf-busy` opens `checker.ts` and starts scrolling as soon as its text is
submitted, while the language server loads the project. It requires real
work-done progress, records the configured memory limit and the combined RSS
of the server's child processes (decimal MB, informational), and contributes to
the same worst-scenario scroll/input readings. The runner puts the fixture's
project-local server on PATH; the untrusted large project is forced to use that
server's adjacent TypeScript. Each run retains a JSONL LSP trace beside the
measurement log. A real definition request is sent once the connection is ready; the comparator
requires its pending interval to overlap the serialized ten-second scroll window.

`perf-palette` opens `src/compiler/checker.ts` on the pinned large fixture, then
runs the command palette and quick open in separate phases. Quick open waits for
its file index before typing. Each phase dispatches 100 query-changing keys
(alternating `a` and Backspace), one display frame apart, through
`window.dispatch_keystroke` and the registered platform text handler. Samples
start at key-down capture and end at submission of the frame that painted the
matching query session/revision/composition stamp. Editor paint cannot complete
a query sample. The record keeps `palette_keystroke_samples` and
`quick_open_keystroke_samples` separate; the comparator rejects either phase
with fewer than 100 samples and reads its nearest-rank p95 into
`palette_keystroke_p95` and `quick_open_keystroke_p95`, each with the approved
10 ms limit. A separate quick-open results phase dispatches 100 further query-changing
keys, each on a display frame after the previous query's results have applied.
It repeatedly types `checker` character by character and backspaces to `c`, then
selects the query and types `tsc` (a many-hit query), backspacing to `t` before
starting the next cycle. Selection changes add no result samples; every sampled
key changes the query to a nonempty value and runs real matching.
Those keys retain key-down → results-applied latency in `quick_open_results_samples`
and do not enter the keystroke-submit arrays. This avoids sampling only the jobs
that survived the rapid typing phase. The nearest-rank `quick_open_results_p95`
is gated at **150 ms** on the same pinned 74k-file large fixture; fewer than 100
applied samples is an error. `quick_open_results_max_ms` retains the longest
observed applied-result interval across both quick-open phases. Superseded
results are dropped, and their match workers stop cooperatively.
These framework-dispatched readings gate popup regressions; they do not settle
the separate physical-key target or prove Gõ Nhanh/Telex behavior.

`perf-carets` opens the pinned large fixture's `src/compiler/checker.ts` and
runs three editor phases. Phase 1 makes 100 carets on consecutive lines with
99 AddCaretBelow keystrokes; phase 2 makes 100 selections of the identifier
`type` using SelectNextOccurrence; phase 3 uses SelectAllOccurrences on the
same identifier, capped at 1000 selections. Each phase alternates `a` and
Backspace through `window.dispatch_keystroke`, one display frame apart, for
100, 100 and 50 text-changing keys respectively. The selected-word replacement
and subsequent typing groups are undone before phase 3 to restore the seed.
The JSON `caret_phases` array retains each phase's samples separately. Its
`selection_count` is the minimum live count among that phase's sampled keys,
so later counts cannot hide a dropped caret. The comparator requires at least
100 phase-1 samples and exactly 100 selections, and gates only their
nearest-rank p95 as `multi_caret_keystroke_p95` at **10 ms**. The occurrence
and capped phase p95 values print as informational; a capped p95 above 50 ms
is marked for investigation. `perf-carets` is part of the default scenario set.

`perf-find` opens the pinned large fixture's `src/compiler/checker.ts` and keeps
three phases separate in `find_phases`. Phase 1 dispatches 100 alternating `a`
and Backspace keys in the find field, one display frame apart. Its matching
field-revision paint and submitted frame close each sample; the nearest-rank
`find_keystroke_p95` is gated at **10 ms**. Phase 2 dispatches 100 changed,
nonempty queries from a fixed stroke list containing `a` (the 20,000-match list
limit), `interface` (a few hundred matches), and `zzz` (no matches). Each key
waits for its own results to apply before the next frame dispatches another,
so cancellation cannot bias the nearest-rank `find_results_p95`, gated at
**50 ms**. Results have their own pending list and bucket. Phase 3 leaves the
bar open on the capped `a` query, focuses the editor, and dispatches 100
alternating edit/Backspace keys; `find_open_editor_keystroke_p95` is
informational, with a report threshold of 10 ms. Every phase retains its match
count; phases 2 and 3 must have observed matches, and all phases require at
least 100 samples.

The same scenario then opens the sample fixture's 27,337,716-byte
`perf/huge.js` in large-file mode and repeats the result stroke list for 100
samples. `find_results_huge_p95` is informational (report above 500 ms).
One editor edit followed by Enter in the find field without an intervening
frame records `find_next_sync_huge_ms` (report above 250 ms). Decimal MB RSS
before opening the huge file and after the huge-file phases is retained as
`find_huge_resident_before_mb` and `find_huge_resident_after_mb`. These values
are printed and do not gate the comparator. `perf-find` joins the default set.

At the end of `perf-find`, an in-memory subphase matches 100,000 synthetic
project-relative file paths against three scope patterns without rendering.
Each pattern compiles once and has one warm-up pass followed by five timed
passes. Every pass checks its match count against the workload's pinned count.
`scope_match_100k_ms` gates the largest of the three median times at **50 ms**.
`scope_compile_ms` reports the combined compilation time. The 50 ms estimate
calls for profiling if the first release reading exceeds 25 ms. Keep the
approved budget fixed.

The first informational find batch additionally compares field typing with
8 ms and results with 30 ms: above either threshold, its report says `STOP`
before work continues on find options. A native run that cannot be performed
is recorded `NOT RUN` with its reason. Formal acceptance still requires the
approved 3/3 rule at 10/50 ms.

The end-of-batch informational runs use a fixed release binary. Record the
three p95 values, load1, and once-per-second `ps -o pcpu=` samples of the
TypeScript server process over the run. Foreground loss is recorded as
`NOT RUN` with its reason. The later three-batch acceptance uses the existing
no-regression and one-re-run rules. The first informational reading follows
caret implementation; the second follows smart-key implementation. An increase
above 2 ms in phase-1 p95 stops work on the subsequent screenshot scenes. If
either reading is `NOT RUN`, the comparison is not evaluated.

For the popup changes, run three complete warm/read batches on one frozen
binary. All three new rows must meet their limits in all three batches. An M1 row
regresses only if it met the limit in all three recorded M1 batches and misses
it in at least two of the three current batches. One re-run of the entire
three-batch set is allowed; a second failure stops acceptance. Preserve every
attempt and report load1 for every batch. The existing M1 misses
(`input_frame_max`, all three scroll rows, and `closed_tabs_resident_over_idle`)
remain reported, without gating this no-regression decision. The comparator's
nonzero exit alone cannot decide popup acceptance because those M1 rows already
missed. The controlled display/idle protocol below still applies to the formal
record; functional runs on another display must state its actual cadence and
cannot claim target acceptance.

Lines above 10,000 bytes use 1,024-byte segments extended to a grapheme boundary.
Only visible segments plus one segment of overscan on either side are shaped.
The cached index retains source bytes, original tab columns and segment origins;
Plex Mono's ASCII cell and cached non-ASCII grapheme width probes establish the
origins without shaping offscreen segments. Local advances use the shaper's f32
arithmetic and segment origins accumulate in f64. Document version changes
invalidate the segment index. Opening a line builds this metadata once; scrolling
does not rescan its text.

`perf-lsp` opens the pinned `src/compiler/checker.ts` and waits for the server
settled state after its first work-done progress has ended; the pinned server
answers signature help with null while that progress is open. Signature help is
invoked once a drawn frame offers the action. It sends 100 alternating letter/Backspace keys inside a fixed
`Debug.assert` call after invoking signature help, then 100 Up/Down keys between
the adjacent `SyntaxKind` and `Diagnostics` identifiers. The first phase rejects
fewer than 90% popup-visible sampled frames. Each identifier must return at
least 1,000 ranges, neither caret may lie on the other's marks, and the second
phase must send at least one request per sampled key. Every fresh answer must
reach its mark paint before the next key. A third, informational phase sends
100 Right/Left keys within a kept mark and verifies no requests were sent.

The scenario then opens File Structure, records its non-zero symbol count and
action-to-list `structure_open_ms`, and sends 100 keys alternating `h` and
Backspace after a `c` seed. Every key leaves a non-empty changed query and waits
for its filtered result to apply. Its gated `structure_results_p95` is key to
result application, with a 150 ms limit. Query paint cannot close this sample.
Go to Symbol follows with an `s` seed, then 100 alternating `a`/Backspace keys,
one per frame. Its gated `symbol_keystroke_p95` is key to query submission, with
a 10 ms limit. Document paint cannot close a query sample. The phase also waits
for actual workspace results; their key-to-application p95 is informational.

All four gated readings use separate phase samples and nearest-rank percentiles,
with at least 100 samples each. A structure phase with no symbols is rejected.
Older three-phase records retain `NOT MEASURED` for the two later rows.
Raw records retain the three entries in `language_phases`; `symbol_phases`
contains structure and workspace measurements, in that order.
`perf-lsp` joins the default set.
The early informational reading additionally reports whether either measured
gated p95 exceeds the 8 ms development stop bar; target values remain unchanged.

Informational answer-to-paint readings retain all raw samples and print their
maximum: `signature_show_ms` and `usage_apply_ms` report above 16 ms, while
request-to-answer `usage_response_ms` reports above 500 ms. Server response time
is never gated. `hover_show_ms`, `hover_show_large_ms` (a fixed 100,000-byte
markdown input through the same adoption path), and `hover_sweep_frame_max`
(200 framework mouse moves over visible text, with their submitted frames)
report above 16 ms. The sweep excludes pre-phase draws and waits for the last
point's submission. If a faithful 200-point path cannot be placed, these three
hover values print `NOT RUN` with the recorded reason. The kept-usage p95 is
informational. `structure_open_ms` and `workspace_symbol_results_p95` report
above 1,000 ms; server response time does not change comparator exit status.

`perf-memory` records the large fixture with the reference directory expanded
and ten real compiler source files open, then after all tabs close. Before
closing, the driver waits until the language server is ready and has
acknowledged the current version of all ten documents, so no `didOpen` or
start-up replay is in flight when the tabs close. This is a wait for a state,
not a longer timer. The closed-tab mark is still taken 200 ms after the close.
Without the wait the close could land while the server's ready-time replay
still held the documents. The row would then time that replay, about 85 MB
returned 0.3–0.4 s later, instead of what closing retains. On a sample copy
it opens `typescript.js`, `min.js`, and `huge.js`. Its closed-tab row,
`closed_tabs_footprint_over_idle`, is the app's physical footprint after all
tabs close minus that same process's physical footprint at interactive, in
decimal MB. It is read with `proc_pid_rusage` (`ri_phys_footprint`), the figure
Activity Monitor shows as Memory. Footprint counts every dirty, compressed and
swapped page the app owns, so memory that a cache or leak keeps after close
still counts. It leaves out clean pages: macOS malloc marks freed pages reusable,
and they stay in Mach RSS until the kernel needs them. The same delta on Mach
RSS is reported as `closed_tabs_resident_over_idle`, informational, with no
limit. Each memory scenario is warmed and read on the second run like the other
scenarios.

The file policy uses decimal bytes: large-file mode above 20,000,000; refusal
above 256,000,000; segmented lines above 10,000. The background reader checks
handle metadata before reading and bounds the read if the file grows. Document
mode is set once at open and survives edits and saves. Language work must obtain
`Document::syntax_snapshot` or `Document::server_snapshot`, which return none in
large-file mode; server snapshots also refuse invalid UTF-8 while permitting
valid read-only definition targets. Large files remain editable and saveable.

Keystroke samples start at the app-shell key-down capture, before editor work,
or at native text-handler entry when there is no raw key. Key release ends that
context and does not start editor work. Successful edits carry document version
and composition-generation stamps; only painting that stamp (or a later stamp
of the same document) and its matching submission finishes the sample. Paint
stamps are retained until journal collection, so delayed collection cannot lose
the earliest submitted frame or mistake a superseded draw for submission. Multiple
callbacks from one key retain the earliest start and latest edit. Timer-only
frames and navigation add no block-1 samples. Block 2 prints `n/a` because the
pin has no public frame-presented hook. Scripted scroll scenarios do not type;
their keystroke row says `pending user run` rather than `not built yet`.

`cargo run --release -p tempest --example input-measurement` is a native functional
check. With `TEMPEST_MEASURE=1`, twenty framework-dispatched keys and one native-only
text callback must produce 21 submitted samples and all eight blocks. Unset must
produce no blocks. These synthetic functional readings are not the physical-key
benchmark; use a fresh sample copy for real typing in `perf/typescript.js`, and
use the clean large fixture with Don't Save for `checker.ts`.

Measurement-enabled directory reads additionally retain `phases_ms` in the order
read/enumeration/allocation, file-type queries, sorting. The nonmeasurement path
uses the same entry/sort behavior without clock probes. The timing probes are
included in the readings, not subtracted. Per-frame `window_focus` and guarded
monitor ticks preserve foreground and covered-window context. The Swift
metadata helper emits no window titles or screen content; its overlap percentage
is the union of higher normal-window bounding rectangles, an approximation of
occlusion rather than a pixel visibility guarantee. Load, thermal state and
every warm/read attempt are retained. Other workloads
are not stopped automatically and a missed limit remains a miss.

`perf-completion` opens `src/compiler/checker.ts` in the clean large TypeScript
fixture at `c63de15a992d37f0d6cec03ac7631872838602cb`. After the server's project
progress has settled, it places the caret at the start of empty line 1481,
inside `createTypeChecker` after `deferredDiagnosticsCallbacks`, types `a`
through the platform path and invokes Trigger Completion. The underlying list
must contain at least 1,000 items; the retained item count is not the filtered
row count. All measured strokes alternate `d` and Backspace, keeping the query
nonempty (`ad`, `a`) and the caret inside the word.

The `completion_phases` JSON array keeps two independent phases:

| Phase | Endpoint and integrity requirements | Gated row |
|---|---|---|
| 1 | At least 100 strokes, one per frame; key to submission of the frame painting that exact document version; popup visible on at least 90% of sampled frames | `completion_keystroke_p95` ≤ 10 ms |
| 2 | At least 100 strokes; wait for each result before the next stroke; key to submission of the frame painting that exact query revision's ranked view, with a 1 s deadline per stroke | `completion_filter_p95` ≤ 50 ms |

After parsing the gated readings, the runner starts a separate
`perf-completion` process with `TEMPEST_PERF_COMPLETION_PHASE=snippet` and a
120 s watchdog. The seed is the prefix `setCachedTyp` at line 1481 of the
pinned `checker.ts`. The real server resolves `setCachedType` to a snippet
with two parameter placeholders and a final stop. The driver inserts 100
lines in the editor, places one caret on each, and accepts the completion
through the editor. All 100 participants must remain live for 100 alternating
`a` and Backspace strokes in the first stop and one Tab to the second. Each
sample ends at submission of the frame that paints its exact document version
and selections.

The separate `<label>.snippet.json` records the seed, stops, participant
count and timings. The table reports the keystroke p95 above 10 ms and the
accept and Tab readings above 16 ms. These rows are informational. A snippet
failure is visible in the table and leaves the gated verdict intact. Use
`--snippet-only <label> perf-completion` to run the seed workload by itself.

Superseded filter jobs are allowed in phase 1 and are not misses. Phase 2
requires both the editor's matching document paint and the successful rank
adoption's matching revision, then their submitted frame. Each phase retains
its expected revisions, revision-tagged samples, minimum underlying item count,
popup-visible frame count and completion flag. The comparator rejects missing,
duplicate or wrong revisions, fewer than 100 samples, too few underlying items,
an incomplete phase, invalid numbers and late filter samples. Samples never
join the ordinary document or other phase's bucket. No scene arrangement
replaces the real completion request or background filter path. Missing
completion rows read `NOT MEASURED`, with no inferred pass.

Completion informational values retain their own readings and never gate on
their duration. The comparator prints the maximum observed value for each:

| Reading | Interval | Report above |
|---|---|---|
| `completion_response_ms` | Completion request to reply receipt | 500 ms |
| `completion_show_ms` | Reply receipt to the first submitted list frame | 16 ms |
| `completion_accept_ms` | Resolved-row acceptance to the submitted accepted document frame | 16 ms |
| `completion_resolve_ms` | Resolve request to reply receipt | 500 ms |
| `completion_doc_show_ms` | Resolve reply receipt to the first submitted documentation panel frame | 16 ms |

The completion scenario is in the default full warm/read set. It permits 180 s
overall for project readiness and the sequential result phase; this does not
change the per-stroke deadline. Before each native measurement, check `uptime`
load1 is below 30, resampling every two minutes while it is higher, and retain
the load in the evidence. A reading taken under high load establishes no pass.
Keep the release binary fixed throughout a measurement set; native scripts
build no application binary. Retain raw logs and untouched native captures;
record the display's scale (including 2× captures) without resizing them.

The early informational command is
`scripts/perf.sh pr6-b44-info perf-completion`. If its
`completion_keystroke_p95` exceeds **8 ms**, report `STOP` before continuing to
the screenshot scenes. This conservative checkpoint does not change the 10 ms
target. A `NOT RUN` command leaves that comparison unevaluated. Formal
acceptance requires both new rows in 3/3 full batches, every previously met
3/3 row compared for regression, and at most one full three-batch re-run.
Running the completion scenario alone supplies no full-set regression verdict.

`NOT RUN` for completion is permitted only for the standing native deferral
under `decisions-autonomy.md`, a missing large fixture, no usable display or
foreground, or a documented server-readiness failure within the scenario limit.
A driver crash, a product-defect phase rejection or a comparator bug is a
failure and must not be relabelled `NOT RUN`. Server response duration never
gates performance acceptance.

## Folded editor

Run `scripts/perf.sh <label> perf-fold` on the frozen release binary with the
DELL P2425H as the main display at 100 Hz. An unavailable display yields
`NOT RUN (display)`. The pinned workload opens `src/compiler/checker.ts`,
dispatches Fold All through the default keymap and waits for a fresh parse,
at least 1,000 adopted folds, and a submitted frame with their fold generation.
Fold All leaves only 109 display rows on this fixture. The driver dispatches
one Unfold at the outer `createTypeChecker` header to expose its nested folds,
then verifies a new submitted frame before sampling.

The scroll driver runs for ten seconds and stops requesting frames at the
clamped end of the range. It needs at least 300 submissions with advancing
display rows and a folded header in the measured viewport. The typing phase
dispatches 100 alternating text and Backspace keystrokes at a visible pin at
least 20 buffer rows from every fold anchor. Each sample ends at the submission
that paints that document, revision and folded viewport. The final fold count
must match the initial typing count and the map-build counter must stay at zero.
The release probes run under `TEMPEST_MEASURE=1`. An invalid viewport, missing
samples, driver error or incomplete shutdown dump fails the run.

The comparator reads the dedicated `fold` data in the shutdown dump.
`fold_scroll_frame_p95` and `fold_keystroke_p95` are informational against
10 ms. Omitted readings display `NOT MEASURED`. If either post-merge reading
exceeds 10 ms, stop that measurement checkpoint and report the reading for
investigation. The comparator exit status follows the existing target table.

The workload-validity smoke is one guarded invocation of
`TEMPEST_SCENE=perf-fold TEMPEST_MEASURE=1` against the pinned fixture.
Its result is the oracle verdict, normal exit, and complete dump.
Take the informational comparator reading after the integration merge.

## Controlled measurement window

For the final protocol, poll `ioreg -c IOHIDSystem` about every 15 seconds and
read `HIDIdleTime` in nanoseconds. Start only after at least 45 seconds idle,
with DELL P2425H main at 100 Hz. Record display/refresh, load, kernel process
names, thermal status and foreground/overlap context. Pause when the user
returns; preserve and invalidate the interrupted attempt, then resume after a
new idle window. Never stop unrelated workloads or change the targets/fixtures.

The startup driver waits for native activation before its first synthetic input.
The interactive timestamp includes that wait. Subsequent foreground loss still
aborts; no script input is redirected to another application.

Run three complete batches without rebuilding:

```sh
scripts/perf.sh final-a
scripts/perf.sh final-b
scripts/perf.sh final-c
```

Each returns nonzero when a limit is missed. Keep every failed/incomplete attempt
under its own label rather than overwriting it. Physical-key readings are separate:
use ABC on a fresh trusted fixture copy, open `perf/typescript.js` from the tree,
wait for syntax/server readiness, type at least 100 edits, quit with Don't Save,
and verify the file's SHA-256 before/after. Repeat three times; block 1 p95 must
be ≤10 ms. For `checker.ts`, the user's real-key block 1 max must be <50 ms.
Framework-dispatched keys are functional checks and cannot settle those targets.

## Latest final record — 2026-11-19

Binary SHA-256:
`8b7b165a96bbfe4a5548f367eb21da8a6e392c2ef7eec8ce1779a897b949c255`.
MacBookPro18,4, M1 Max, 32 GiB RAM, macOS 26.6.2 (25G83), DELL P2425H main
1920×1080 at 100 Hz, dark appearance, TypeScript 5.9.3/server 6.1.0. All three
batches completed 20 warm/read launches with identical binary audits and no
user HID return or post-interactive foreground/overlap failure. Background load1
was 63.52–123.79 with about 400–410 node processes; these idle windows did not
provide a quiet-machine baseline. No timing was subtracted.

**Performance acceptance is open.** All three comparator exits were 1. The
values below are the unchanged warm-second gate readings; a metric is met only
if all three batches meet its limit. Units are the target file's decimal MB/ms.

| Metric | Limit | final-a | final-b | final-c | All three |
|---|---|---:|---:|---:|---|
| folder_interactive | 400 ms | 365.339 ms | 335.125 ms | 322.245 ms | met |
| folder_over_sample | 50 ms | -15.311 ms | 2.172 ms | -67.288 ms | met |
| folder_listings_before_interactive | 1 count | 1.000 count | 1.000 count | 1.000 count | met |
| huge_directory_expand | 250 ms | 56.482 ms | 46.820 ms | 47.759 ms | met |
| input_frame_max | 50 ms | 36.565 ms | 35.368 ms | 60.028 ms | missed — STOP-6 |
| checker_open | 150 ms | 36.093 ms | 31.978 ms | 30.578 ms | met |
| typescript_open | 300 ms | 27.568 ms | 53.132 ms | 33.852 ms | met |
| minified_open | 300 ms | 36.521 ms | 40.202 ms | 66.262 ms | met |
| huge_open | 800 ms | 86.303 ms | 37.398 ms | 41.581 ms | met |
| checker_coloured | 3000 ms | 242.860 ms | 209.032 ms | 264.409 ms | met |
| typescript_coloured | 10000 ms | 659.149 ms | 692.484 ms | 985.732 ms | met |
| scroll_frame_p95 | 10 ms | 4.598 ms | 12.326 ms | 4.043 ms | missed — STOP-6 |
| scroll_frame_max | 20 ms | 35.265 ms | 38.849 ms | 39.945 ms | missed — STOP-6 |
| scroll_ticks_missed | 1 percent | 2.200 percent | 9.372 percent | 3.696 percent | missed — STOP-6 |
| idle_resident | 300 MB | 111.116 MB | 111.264 MB | 111.165 MB | met |
| idle_resident_over_sample | 30 MB | -1.376 MB | 0.606 MB | -0.950 MB | met |
| source_tabs_resident | 700 MB | 271.139 MB | 271.303 MB | 275.087 MB | met |
| performance_tabs_resident | 1200 MB | 375.276 MB | 392.528 MB | 345.129 MB | met |
| closed_tabs_resident_over_idle | 100 MB | 147.309 MB | 145.490 MB | 149.537 MB | missed — STOP-6 |
| tsserver_memory_default | 4096 MB | 4096.000 MB | 4096.000 MB | 4096.000 MB | met |
| keystroke_submitted_p95 | 10 ms | n/a | n/a | n/a | pending user |

The pending definition overlapped real scroll by 644.036/733.024/569.179 ms;
work-done initialization progress and the 4096 MB setting were observed in all
three LSP traces. Server-child RSS was 734.904/733.528/699.711 MB (informational).
The busy-scroll case still missed its limits in A/C, so PT5 remains open.

Tree draw spikes included 24.798 ms wall/2.312 ms thread CPU (A) and
39.374/3.421 (C); B's huge-file spike was 36.223/3.585. This separates much of
the wall delay from Tempest CPU work without proving a specific scheduler or
native wait cause. C also missed the loading-input maximum at 60.028 ms.

After tab close, RSS remained +145–150 MB over idle. An expanded-tree control
accounted for about 21 MB. Independent parser-allocation profiling freed live
trees/buffers while their allocator pages remained resident; there was no live
syntax-owner leak in the close regression checks. Diagnostic pressure relief
after close returned zero; a Nano-off control also failed to remove retention.
No ineffective allocator workaround, measurement delay or changed limit shipped.

Definition change (perf-fixes, 2026-12-04): the closed-tab row moved from Mach
RSS to physical footprint with the same 100 MB limit. No product memory change
was made. After close, live malloc was 44.2 MB against 42.6 MB in the no-tabs
control, footprint was 105.3 MB against 103.0 MB, and about 103 MB of
MALLOC_SMALL stayed resident but not dirty (`target/perf/dbgt-mem1`,
`dbgt-ctl1`). The new row has no M1 baseline and is gated from its first formal
batch. Earlier records of `closed_tabs_resident_over_idle` are RSS readings and
stay as written.

Scenario change (perf-fixes, 2026-12-05): the large memory scenario now waits
for the language server to acknowledge all ten documents before closing
them. Limit, comparator and the 200 ms close delay are unchanged. At the old
precondition the 200 ms mark read 116–127 MB over interactive. About 34 MB of
that was the expanded tree, about 14 MB was live LSP replay data for the
closed documents, and about 70 MB was freed malloc pages those blocks kept
dirty. All of it except the tree was returned 300–375 ms after the close
(`reports/debug-261205-0210-perf-memory2.md`).

Physical-key p95/PT8, real scrolling feel, Gõ Nhanh/Telex and user visual verdicts
remain unmeasured here. [The visual record](visual-review.md) tracks the final
36 PNGs and live checks. Full raw logs and machine/binary audits remain under
`target/perf/final-{a,b,c}/`; tables are `target/perf/final-{a,b,c}.txt`.

## PR-2 record — pending-user

The formal record and all physical-key evidence are **pending-user**, deferred
to the user session. No PR-2 performance acceptance or no-regression decision
has been made. Keep one frozen release binary for the whole formal set, with
no user settings or keymap, DELL P2425H main at 100 Hz, the controlled idle
protocol above, and load1 recorded for every batch.

| Formal batch | Required command | Load1 / raw record / target decision |
|---|---|---|
| pr2-a | `scripts/perf.sh pr2-a` | pending-user |
| pr2-b | `scripts/perf.sh pr2-b` | pending-user |
| pr2-c | `scripts/perf.sh pr2-c` | pending-user |

| Formal check / physical-key slot | Record |
|---|---|
| Both picker keystroke rows for palette and quick open at their approved limits, plus the separately documented quick-open results row | pending-user |
| `folder_interactive` and `folder_over_sample` no-regression decision, covering synchronous configuration reads | pending-user |
| Remaining M1 rows under the existing 3/3 baseline versus ≥2/3 current-miss rule; one complete three-batch re-run allowed, preserving every attempt | pending-user |
| Existing M1 misses (`input_frame_max`, three scroll rows, `closed_tabs_resident_over_idle`) reported without gating that no-regression decision | pending-user |
| Physical-key ABC runs: input source, ≥100 edits per run, block-1 p95 and sample count, original/final fixture hashes, raw records | pending-user |
| Physical-key `checker.ts` block-1 maximum | pending-user |
| Physical-key run at a non-default editor font size: actual font size, input source, edit count, block-1 p95/max, fixture hashes and raw record | pending-user |
| CP-C user performance verdict | pending-user |

The two keystroke rows and the results row each require all three formal batches
to meet their limits. The comparator exit alone cannot decide acceptance because
M1 already recorded misses. No physical-key value or user verdict is pre-filled.

### Informational native subset — 2026-11-20

Source `f75175c`, release SHA-256:
`8a9020e98cfaca63aa6f1b13dc1648ad99362f99aac4fe357751a6731056964f`.
The same binary produced the PR-2 screenshots and remained byte-identical before
and after the native attempts. A preserved copy is
`<plans>/reports/cook-b11-evidence/pr2-release-tempest`.
`<plans>` is the maintainer's evidence archive, which is not part of this repository.
Every launch used the application's temporary scene configuration directory;
no user settings or keymap was loaded. The large fixture stayed clean at pin
`c63de15a992d37f0d6cec03ac7631872838602cb`.

Actual main display: **Color LCD / Built-in Retina Display, 3024×1964 pixels,
scale 2×, 120 Hz mode**. CoreGraphics supplied its current main-display mode and
AppKit reported 120 maximum FPS; `system_profiler` omits the built-in cadence.
All 18 completed native records reported **8.333333 ms** refresh intervals.
The evidence-only runner reused `scripts/perf.py`'s native `run` and `readings`
functions, including refresh/integrity checks, without running the target
comparator or changing the display, limits or fixtures.

Completed **18 launches**: warm/read pairs for large and sample startup, tree,
`checker.ts`, `typescript.js`, `min.js`, `huge.js`, and large/sample memory.
Load1 was 22.79 at start and ranged 17.94–24.87 in the retained machine samples.
These are warm-second functional readings on the available display, with no
quiet-machine or formal target claim. Scroll/input figures below cover only the
completed tree/file cases; they exclude busy scrolling.

| Metric | Informational warm-second value |
|---|---:|
| folder_interactive | 699.387 ms |
| folder_over_sample | -193.873 ms |
| folder_listings_before_interactive | 1.000 count |
| idle_resident | 119.112 MB |
| idle_resident_over_sample | -0.573 MB |
| huge_directory_expand | 67.363 ms |
| input_frame_max | 47.288 ms |
| scroll_frame_p95 | 7.026 ms |
| scroll_frame_max | 30.130 ms |
| scroll_ticks_missed | 5.399 percent |
| checker_open | 31.875 ms |
| checker_coloured | 281.480 ms |
| typescript_open | 41.660 ms |
| typescript_coloured | 1172.757 ms |
| minified_open | 66.381 ms |
| huge_open | 55.712 ms |
| source_tabs_resident | 261.390 MB |
| performance_tabs_resident | 327.680 MB |
| closed_tabs_resident_over_idle | 113.918 MB |

| Uncompleted scenario / input evidence | Status |
|---|---|
| `perf-busy`, including busy scroll, definition overlap and server-memory readings | **NOT RUN to completion** — first attempt interrupted: `tempest-perf-failed: foreground lost before scripted input` while the user was active; HID idle 0.065 s. Attempt preserved. |
| `perf-palette`: palette and quick-open submitted-key phases, result phase, their p95 rows and sample counts | **NOT RUN** — skipped after the foreground interruption while the user was active. No picker measurements are inferred. |
| Physical-key readings, including the non-default font-size run | pending-user |

The smaller informational subset was explicitly accepted after the interruption;
no retry was made while the user was using the machine. It does not replace any
`pr2-a`/`pr2-b`/`pr2-c` slot. Full default `scripts/perf.sh` batches and the picker
readings remain unmeasured here. Raw completed launches and the interrupted
busy attempt remain under `target/perf/pr2-functional/`, with copied evidence in
`<plans>/reports/cook-b11-evidence/pr2-functional/`.
`audit.json` records the display, binary and interruption; the subset values are
in `readings-informational-subset.json`. The runner and its complete failure
output are preserved as `run-functional-perf.py` and `221-functional.log` in the
evidence directory. The interrupted command returned 1; it is not a completed
full-batch result.

## PR-3 record — 2026-11-21, formal batches NOT RUN

The formal three-batch record remains deferred under the standing manual-session
decision. The required **DELL P2425H main at 100 Hz is unavailable**: the actual
main display is **GIGABYTE G24F, 1920×1080 at 60 Hz, scale 1×**; the other online
display is DELL P2419H at 60 Hz. No display setting, target or fixture pin was
changed. The controlled protocol above requires the 100 Hz display; functional
runs on this 60 Hz display cannot establish formal target acceptance.

Release source: `c92387c5bebafbc1bbc276a03d08de0bd912eb19`. Frozen binary
identity for this evidence set, SHA-256:
`9f1c706cd077f61b4db16c30b78d2ceefc61cc7a509c31b0dc13246abc5ee3c6`.
The same unchanged `target/release/tempest` produced the PR-3 screenshots and
the informational caret run below. Native scripts built no application binary.
Its hash was checked before and after the native work. The evidence and display
inventory are preserved under
`<plans>/reports/cook-b20-evidence/`.

| Formal batch | Required command | Preflight load1 | Status / reason |
|---|---|---:|---|
| pr3-a | `scripts/perf.sh pr3-a` | 87.83 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr3-b | `scripts/perf.sh pr3-b` | 87.83 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr3-c | `scripts/perf.sh pr3-c` | 87.83 | NOT RUN — required 100 Hz main display unavailable; not launched |

These are preflight machine snapshots, not attempted-batch readings. HID idle
was 1089.43–1089.57 seconds, so idle eligibility alone did not supply the required
display. `formal-perf-preflight.json` retains each slot, reason, time, load and
the binary hash. No comparator table exists for these unlaunched slots. The
one complete three-batch re-run allowance remains unused.

### PR-3 formal measurement slots

All limits are unchanged. No measurement or verdict is inferred for an
unlaunched slot, including the two informational phases.

| Metric | Limit / role | pr3-a | pr3-b | pr3-c |
|---|---|---|---|---|
| folder_interactive | 400 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_over_sample | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_listings_before_interactive | 1 count | NOT RUN | NOT RUN | NOT RUN |
| huge_directory_expand | 250 ms | NOT RUN | NOT RUN | NOT RUN |
| input_frame_max | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_open | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| minified_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| huge_open | 800 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_coloured | 3000 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_coloured | 10000 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_max | 20 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_ticks_missed | 1 percent | NOT RUN | NOT RUN | NOT RUN |
| idle_resident | 300 MB | NOT RUN | NOT RUN | NOT RUN |
| idle_resident_over_sample | 30 MB | NOT RUN | NOT RUN | NOT RUN |
| source_tabs_resident | 700 MB | NOT RUN | NOT RUN | NOT RUN |
| performance_tabs_resident | 1200 MB | NOT RUN | NOT RUN | NOT RUN |
| closed_tabs_resident_over_idle | 100 MB | NOT RUN | NOT RUN | NOT RUN |
| tsserver_memory_default | 4096 MB | NOT RUN | NOT RUN | NOT RUN |
| keystroke_submitted_p95 | 10 ms; physical-key evidence separate | NOT RUN | NOT RUN | NOT RUN |
| palette_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_results_p95 | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| multi_caret_keystroke_p95 | 10 ms; phase 1 | NOT RUN | NOT RUN | NOT RUN |
| occurrence_caret_keystroke_p95 | Informational; phase 2 | NOT RUN | NOT RUN | NOT RUN |
| capped_caret_keystroke_p95 | Informational; investigate above 50 ms; phase 3 | NOT RUN | NOT RUN | NOT RUN |

The 100-caret row's required 3/3 decision, all three picker-row decisions and
M1 no-regression are **not evaluated**. When the formal set runs, phase 1 must
retain 100 live selections and at least 100 submitted samples in each batch;
its p95 and the picker rows must meet their limits in all three. A row met in
all three M1 batches must not miss in at least two current batches. Report the
existing M1 misses (`input_frame_max`, all three scroll rows and
`closed_tabs_resident_over_idle`) without gating them as new regressions.
Preserve all attempts and comparator tables; if a gated row still fails after
the one full re-run, stop and hand back all six tables. No target is relaxed.

### PR-3 informational caret run on the available display

`scripts/perf.sh pr3-b20-info perf-carets` exited 0 on the same binary, using
the clean large fixture at `c63de15a992d37f0d6cec03ac7631872838602cb` and isolated
scene configuration. Both native launches reported **16.666667 ms** refresh,
consistent with the actual 60 Hz main display, and completed without a runner
foreground-loss, submission or sample-integrity error. Warm/read starting
load1 was **66.04 / 83.85**. This is an informational scenario-only run;
it supplies none of the three formal slots above.

| Phase | Live selection count | Submitted samples | Warm-second p95 |
|---|---:|---:|---:|
| 100 consecutive carets | 100 | 100 | 6.036583 ms |
| Occurrence selections | 100 | 100 | 2.900583 ms |
| Select all occurrences, capped | 1000 | 50 | 7.366292 ms |

The capped informational value is below the 50 ms investigation threshold.
The native raw logs, LSP traces, machine snapshots and original comparator
table remain in `target/perf/pr3-b20-info/` and `target/perf/pr3-b20-info.txt`,
with byte-for-byte evidence copies and `perf-info-audit.json` in the evidence
directory. The comparator's generic `not built yet` cells mean those scenarios
were not selected for this run; they provide no picker or M1 measurement.

Physical-key p95, Gõ Nhanh/Telex behavior, formal performance acceptance and the
CP-3B user verdict remain **pending-user**. The visual/input checklist and the
separate gate before PR-4 are in [the PR-3 visual record](visual-review.md#pr-3-multi-caret-review--2026-11-21).

## PR-4 record — 2026-11-22, formal batches NOT RUN

The formal three-batch record remains deferred under the standing manual-session
decision. The required **DELL P2425H main at 100 Hz is unavailable**: actual
main display **GIGABYTE G24F, 1920×1080 at 60 Hz, scale 1×**; the other attached
display is DELL P2419H at 60 Hz. No display setting, target or fixture pin was
changed. Functional readings on this display cannot establish formal acceptance
under the controlled protocol above, so no native performance batch was launched.

Release source: `a01fec1274ae982d9258f5c97206808b615e20e7`, including the three
find-bar fixes after the screenshot-scene item. Frozen `target/release/tempest`
SHA-256:
`5b7b8350378089d058acf6fd1be76c65076b1d645696409e3bea5f2858360e42`.
The same unchanged binary produced the ten PR-4 screenshots. Its hash was
checked before and after native capture and at each formal-slot preflight.
Native scripts built no application binary; no frozen binary under the reports
directory was modified. The large fixture is clean at the unchanged pin
`c63de15a992d37f0d6cec03ac7631872838602cb`.

| Formal batch | Required command | Preflight load1 | Status / reason |
|---|---|---:|---|
| pr4-a | `scripts/perf.sh pr4-a` | 46.03 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr4-b | `scripts/perf.sh pr4-b` | 46.03 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr4-c | `scripts/perf.sh pr4-c` | 46.03 | NOT RUN — required 100 Hz main display unavailable; not launched |

These are preflight snapshots, not attempted-batch readings. HID idle was
1060.50–1060.63 seconds; idle eligibility alone did not supply the required
display. The display inventory, per-slot UTC time, load1, HID idle, source and
binary hash are retained in `formal-perf-preflight.json` under
`<plans>/reports/cook-b28-evidence/`.
No comparator table or timing sample exists for an unlaunched slot. No separate
informational `perf-find` run was taken. The one complete three-batch re-run
allowance remains unused.

### PR-4 formal measurement slots

Every `NOT RUN` cell below has the display-unavailability reason above. Limits
are unchanged; neither new-row acceptance nor no-regression is inferred.

| Metric | Limit / role | pr4-a | pr4-b | pr4-c |
|---|---|---|---|---|
| folder_interactive | 400 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_over_sample | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_listings_before_interactive | 1 count | NOT RUN | NOT RUN | NOT RUN |
| huge_directory_expand | 250 ms | NOT RUN | NOT RUN | NOT RUN |
| input_frame_max | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_open | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| minified_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| huge_open | 800 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_coloured | 3000 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_coloured | 10000 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_max | 20 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_ticks_missed | 1 percent | NOT RUN | NOT RUN | NOT RUN |
| idle_resident | 300 MB | NOT RUN | NOT RUN | NOT RUN |
| idle_resident_over_sample | 30 MB | NOT RUN | NOT RUN | NOT RUN |
| source_tabs_resident | 700 MB | NOT RUN | NOT RUN | NOT RUN |
| performance_tabs_resident | 1200 MB | NOT RUN | NOT RUN | NOT RUN |
| closed_tabs_resident_over_idle | 100 MB | NOT RUN | NOT RUN | NOT RUN |
| tsserver_memory_default | 4096 MB | NOT RUN | NOT RUN | NOT RUN |
| keystroke_submitted_p95 | 10 ms; physical-key evidence separate | NOT RUN | NOT RUN | NOT RUN |
| palette_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_results_p95 | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| multi_caret_keystroke_p95 | 10 ms; 100 live carets | NOT RUN | NOT RUN | NOT RUN |
| find_keystroke_p95 | 10 ms; checker.ts, phase 1 | NOT RUN | NOT RUN | NOT RUN |
| find_results_p95 | 50 ms; checker.ts, phase 2 | NOT RUN | NOT RUN | NOT RUN |
| scope_match_100k_ms | 50 ms for 100,000 in-memory paths | NOT RUN | NOT RUN | NOT RUN |

The two find rows, three picker rows and 100-caret row must each meet their
limits in **3/3** completed formal batches on one frozen release binary.
Find phases 1–3 each require at least 100 samples, kept apart, and their match
counts; results and editor phases must observe matches. The huge-file results
phase also requires at least 100 applied samples and a nonzero match count.
Picker phases retain their separate sample buckets; caret phase 1 must retain
100 live selections and at least 100 submitted samples in every batch.

A row met in all three M1 batches must not miss in at least two current
batches. Previously met rows include startup, file-open/colour, directory,
memory and server-limit rows; no such decision is evaluated here. Existing M1
misses (`input_frame_max`, the three scroll rows and
`closed_tabs_resident_over_idle`) must still be reported without treating them
as new regressions. Preserve every attempt and comparator table. One complete
three-batch re-run is allowed; if a gated row still fails, stop and hand back
all six comparator tables. No target is relaxed.

### PR-4 informational measurement slots

All readings are absent for the same display reason. Apply duration, undo
duration and match count are separate values; no apply or undo was timed.

| Metric | Report threshold / role | pr4-a | pr4-b | pr4-c |
|---|---|---|---|---|
| find_open_editor_keystroke_p95 | Report above 10 ms; checker.ts, bar open on capped query, phase 3 | NOT RUN | NOT RUN | NOT RUN |
| find_results_huge_p95 | Report above 500 ms; huge.js, large-file mode | NOT RUN | NOT RUN | NOT RUN |
| find_next_sync_huge_ms | Report above 250 ms; edit then Enter before results arrive | NOT RUN | NOT RUN | NOT RUN |
| find_huge_resident_before_mb | Decimal MB RSS before opening huge.js; no threshold | NOT RUN | NOT RUN | NOT RUN |
| find_huge_resident_after_mb | Decimal MB RSS after huge-file phases; no threshold | NOT RUN | NOT RUN | NOT RUN |
| replace_all_ms | Report above 250 ms; checker.ts, `const` → `let` apply | NOT RUN | NOT RUN | NOT RUN |
| replace_all_undo_ms | Undo duration, ms; informational, no threshold | NOT RUN | NOT RUN | NOT RUN |
| replace_all_match_count | Real `const` match count; must be nonzero | NOT RUN | NOT RUN | NOT RUN |
| replace_all_line_start_ms | Report above 250 ms; checker.ts, regex `^` → `// ` apply | NOT RUN | NOT RUN | NOT RUN |
| replace_all_line_start_undo_ms | Undo duration, ms; informational, no threshold | NOT RUN | NOT RUN | NOT RUN |
| replace_all_line_start_match_count | Real line-start match count; about 53,777 expected, not measured | NOT RUN | NOT RUN | NOT RUN |
| occurrence_caret_keystroke_p95 | Caret phase 2; informational, no threshold | NOT RUN | NOT RUN | NOT RUN |
| capped_caret_keystroke_p95 | Caret phase 3; investigate above 50 ms | NOT RUN | NOT RUN | NOT RUN |

### Report to the user

The **250 ms, 500 ms and 10 ms informational comparisons are NOT RUN**;
there is no measured exceedance or pass to report. Formal find acceptance,
picker/multi-caret acceptance and no-regression remain unevaluated because the
required 100 Hz main display is unavailable. Physical-key p95 and Gõ Nhanh /
Telex behavior remain **pending-user**. The six input checks that gate PR-5
and the remaining CP-4B visual/live checks are in
[the PR-4 visual record](visual-review.md#pr-4-find-and-replace-review--2026-11-22).

## PR-5 record — 2026-11-23, formal batches NOT RUN

The required **DELL P2425H main at 100 Hz is unavailable**. Actual main display:
**GIGABYTE G24F, 1920×1080 at 60 Hz**; the other attached display is DELL
P2419H at 60 Hz. Native screenshot logs report scale 1×. The controlled
protocol above cannot be met on this display, so **no formal native performance
batch was launched**. All slots below are `NOT RUN` for that reason, as allowed
by the accepted evidence plan. Manual performance remains deferred to the user's
final M2 review under the standing autonomous-checkpoint directive.

Release code source: `66f5a95`. Frozen `target/release/tempest` SHA-256, recorded
before the first native capture and rechecked afterward and at each perf slot:
`b2a33188ccea4735740744003e2e061f38bc9c9b02ea801d5404a43f212d00f3`.
Documentation-only commits do not change this binary. No frozen binary under
the reports directory was touched, and native scripts built no application.
The large fixture is clean at the unchanged approved pin
`c63de15a992d37f0d6cec03ac7631872838602cb`.

| Formal batch | Required command | Preflight load1 | Status / reason |
|---|---|---:|---|
| pr5-a | `scripts/perf.sh pr5-a` | 33.58 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr5-b | `scripts/perf.sh pr5-b` | 33.58 | NOT RUN — required 100 Hz main display unavailable; not launched |
| pr5-c | `scripts/perf.sh pr5-c` | 33.58 | NOT RUN — required 100 Hz main display unavailable; not launched |

These are three preflight snapshots, not attempted-batch measurements. UTC times,
load1, HID idle (8370.23–8371.31 seconds), source HEAD, fixture pin/cleanliness
and binary SHA-256 are retained in `formal-perf-preflight.json` under
`<plans>/reports/cook-b37-evidence/`, with the display
inventory and thermal snapshot. Idle eligibility does not supply the required
display. No timing sample or comparator table exists for an unlaunched slot;
no six-table failure or re-run decision can be inferred. The one complete
three-batch re-run allowance remains unused.

### PR-5 formal measurement slots

Every `NOT RUN` cell has the display-unavailability reason above. These are the
unchanged rows of `scripts/perf-targets.txt`; absence of a reading establishes
neither a pass nor a regression.

| Metric | Limit / role | pr5-a | pr5-b | pr5-c |
|---|---|---|---|---|
| folder_interactive | 400 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_over_sample | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_listings_before_interactive | 1 count | NOT RUN | NOT RUN | NOT RUN |
| huge_directory_expand | 250 ms | NOT RUN | NOT RUN | NOT RUN |
| input_frame_max | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_open | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| minified_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| huge_open | 800 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_coloured | 3000 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_coloured | 10000 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_max | 20 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_ticks_missed | 1 percent | NOT RUN | NOT RUN | NOT RUN |
| idle_resident | 300 MB | NOT RUN | NOT RUN | NOT RUN |
| idle_resident_over_sample | 30 MB | NOT RUN | NOT RUN | NOT RUN |
| source_tabs_resident | 700 MB | NOT RUN | NOT RUN | NOT RUN |
| performance_tabs_resident | 1200 MB | NOT RUN | NOT RUN | NOT RUN |
| closed_tabs_resident_over_idle | 100 MB | NOT RUN | NOT RUN | NOT RUN |
| tsserver_memory_default | 4096 MB | NOT RUN | NOT RUN | NOT RUN |
| keystroke_submitted_p95 | 10 ms; physical-key evidence separate | NOT RUN | NOT RUN | NOT RUN |
| palette_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_results_p95 | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| multi_caret_keystroke_p95 | 10 ms; 100 live carets | NOT RUN | NOT RUN | NOT RUN |
| find_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| find_results_p95 | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| signature_keystroke_p95 | 10 ms; signature visible on at least 90% of sampled frames | NOT RUN | NOT RUN | NOT RUN |
| usage_keystroke_p95 | 10 ms; alternating identifiers, at least 1000 ranges each, requests at least keys | NOT RUN | NOT RUN | NOT RUN |
| symbol_keystroke_p95 | 10 ms; key to workspace-query submission | NOT RUN | NOT RUN | NOT RUN |
| structure_results_p95 | 150 ms; key to filtered results, nonzero symbol count | NOT RUN | NOT RUN | NOT RUN |

The four new language-feature rows must meet their limits in **3/3** completed
batches on one frozen binary. Each phase needs at least 100 separate samples;
structure queries stay nonempty and changed. Usage sampling alternates between
two identifiers, never inside the other one's marks, waits for fresh mark paint
and exercises the request path on every key. Signature's popup-visible count,
usage range/request counts and structure's symbol count must be retained, so a
silent feature cannot pass. The retained-mark phase is separate and informational.

The three picker rows, 100-caret row and two find rows must still meet their
approved limits. A previously met 3/3 row must not miss in at least two current
batches. The existing M1 misses (`input_frame_max`, all three scroll rows and
`closed_tabs_resident_over_idle`) remain reported without inventing a new
no-regression failure. Scrollbar/widget operation-count tests do not replace
the native scroll readings. None of these acceptance/no-regression decisions
is evaluated here. Preserve every attempt; after the single allowed complete
three-batch re-run, a remaining gated failure stops acceptance and all six
comparator tables must be handed back. Targets and fixture pins do not change.

### PR-5 informational measurement slots

All contract AL readings are absent for the same display reason. The three
hover readings require the faithful 200-point pointer path and its frames;
there was no attempt to drive it here. Server response time is informational.

| Metric | Report threshold / role | pr5-a | pr5-b | pr5-c |
|---|---|---|---|---|
| hover_show_ms | Report above 16 ms; answer received to card paint | NOT RUN | NOT RUN | NOT RUN |
| hover_show_large_ms | Report above 16 ms; fixed 100000-byte markdown answer through arrange/adoption path | NOT RUN | NOT RUN | NOT RUN |
| signature_show_ms | Report above 16 ms; answer received to panel paint | NOT RUN | NOT RUN | NOT RUN |
| usage_apply_ms | Report above 16 ms; answer received to marks paint | NOT RUN | NOT RUN | NOT RUN |
| usage_response_ms | Report above 500 ms; request to answer, never gated | NOT RUN | NOT RUN | NOT RUN |
| structure_open_ms | Report above 1000 ms; action to list shown on checker.ts | NOT RUN | NOT RUN | NOT RUN |
| workspace_symbol_results_p95 | Report above 1000 ms; key to results applied | NOT RUN | NOT RUN | NOT RUN |
| hover_sweep_frame_max | Report above 16 ms; faithful sweep across 200 text points | NOT RUN | NOT RUN | NOT RUN |
| usage_kept_keystroke_p95 | Informational; at least 100 Left/Right keys inside a kept mark, no requests | NOT RUN | NOT RUN | NOT RUN |

Earlier informational caret/find/replace readings are also NOT RUN for these
three unlaunched slots, including the existing 50 ms capped-caret, 10 ms
find-open-editor, 500 ms huge-find and 250 ms synchronous-find/replace report
thresholds. No apply/undo time, match/sample/range/request count or server CPU
sample is inferred.

### Report to the user

The **16 ms, 500 ms and 1000 ms informational comparisons are NOT RUN**;
there is no measured exceedance or pass. Formal acceptance of all four new
rows, continued picker/multi-caret/find acceptance and no-regression remain
unevaluated until the controlled three-batch set can run. Physical-key p95,
Gõ Nhanh / Telex input and manual look approval remain **pending-user** in
[the PR-5 visual record](visual-review.md#pr-5-language-features-review--2026-11-23).

Separately, the earlier informational native `perf-lsp` attempt stopped in the
signature phase with `signature server did not settle within the scenario limit`.
That is an unresolved diagnostic finding, not a valid timing or a display-only
excuse. The root's `decisions-reconcile-pr5a.md` assigns diagnosis before CP-5C
reconciles; its original attempt remains under
`<plans>/reports/cook-b35-evidence/native-perf/`.
No additional informational run or readiness fix was included in this record.
The later diagnosis found two driver defects: the action was dispatched before
a frame offered it, and the settled state was accepted before the server's
project-load progress began. With both fixed, the signature phase completes
natively; the usage phase then timed out under the shared 30 s scenario
deadline while full answers kept arriving (informational, recorded in the PR-5
test report).


## PR-6 record — 2026-11-24, formal batches NOT RUN

All three full native slots are **NOT RUN under CL.6's standing native
deferral in decisions-autonomy.md**. The controlled display prerequisite is
also unmet: **Color LCD, 3024×1964 Retina, is main**; the attached DELL P2425H
reports 100 Hz but is secondary, alongside the DELL P2319H at 60 Hz.
system_profiler does not report a fixed refresh for the main Retina display.
No display configuration was changed and no perf driver was launched.

Release built at source `9f0717e286ce5777051b6d9285cfba7718d50372` and held
fixed at `target/release/tempest`, SHA-256 recorded before any measurement slot:
`e518ec6250f638f2baa2d6bb6e5375709bffe69f9e52a050651009e01502cf8a`.
The same hash was checked at each slot. This is also the byte-identical release
used for the untouched 2× visual originals. Documentation-only commits do not
change it. No frozen binary under the reports directory was touched, and native
scripts built no application. One existing cargo target directory was used.
The large fixture is clean at approved pin
`c63de15a992d37f0d6cec03ac7631872838602cb`.

| Formal batch | Required full-set command | Preflight load1 from uptime | Status / CL.6 reason |
|---|---|---:|---|
| pr6-a | `scripts/perf.sh pr6-a` | 29.07 | NOT RUN — standing native deferral; not launched |
| pr6-b | `scripts/perf.sh pr6-b` | 28.34 | NOT RUN — standing native deferral; not launched |
| pr6-c | `scripts/perf.sh pr6-c` | 28.34 | NOT RUN — standing native deferral; not launched |

All three load1 snapshots were **below 30 on the first check**. These are
preflight observations, not measurements or a claimed 60-minute load timeout.
The deferral/display prerequisite applies independently of load. Before a
future launch, read uptime; when load1 is at least 30, sample every two minutes
for at most 60 minutes. If low load never arrives, record NOT RUN under CL.6's
standing deferral and retain the slot in the PR-6 manual checklist. Do not
stop unrelated workloads. Also require the controlled main display, 45 seconds
HID idle, foreground and unobscured app, and preserve interruptions.

Per-slot UTC time, literal uptime output, load1, binary hash, fixture pin and
cleanliness, display inventory, HID idle and thermal snapshots are in
`<plans>/reports/cook-b46-evidence/formal-perf-preflight.json`;
kernel process names are in `kernel-processes.txt` beside it.
No timing sample, comparator table, count, visible-frame share or phase result
exists for these unlaunched slots. The one complete three-batch re-run remains
unused. All three full-set slots are appended within the PR-6 section of the
external `manual-checks.md` for the user's final M2 review.

The required future set is the complete default scenario set, not completion
alone: `perf-open`, `perf-tree`, `perf-file`, `perf-memory`, `perf-busy`,
`perf-palette`, `perf-carets`, `perf-find`, `perf-lsp`, `perf-completion`.
Each scenario retains both launches and reports its warm second run.

### PR-6 formal measurement slots

Every NOT RUN cell below has the CL.6 standing-deferral reason above.
These are all 33 unchanged rows of `scripts/perf-targets.txt`; absence of a
reading establishes neither a pass nor a regression.

| Metric | Limit | pr6-a | pr6-b | pr6-c |
|---|---|---|---|---|
| folder_interactive | 400 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_over_sample | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| folder_listings_before_interactive | 1 count | NOT RUN | NOT RUN | NOT RUN |
| huge_directory_expand | 250 ms | NOT RUN | NOT RUN | NOT RUN |
| input_frame_max | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_open | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| minified_open | 300 ms | NOT RUN | NOT RUN | NOT RUN |
| huge_open | 800 ms | NOT RUN | NOT RUN | NOT RUN |
| checker_coloured | 3000 ms | NOT RUN | NOT RUN | NOT RUN |
| typescript_coloured | 10000 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_frame_max | 20 ms | NOT RUN | NOT RUN | NOT RUN |
| scroll_ticks_missed | 1 percent | NOT RUN | NOT RUN | NOT RUN |
| idle_resident | 300 MB | NOT RUN | NOT RUN | NOT RUN |
| idle_resident_over_sample | 30 MB | NOT RUN | NOT RUN | NOT RUN |
| source_tabs_resident | 700 MB | NOT RUN | NOT RUN | NOT RUN |
| performance_tabs_resident | 1200 MB | NOT RUN | NOT RUN | NOT RUN |
| closed_tabs_resident_over_idle | 100 MB | NOT RUN | NOT RUN | NOT RUN |
| tsserver_memory_default | 4096 MB | NOT RUN | NOT RUN | NOT RUN |
| keystroke_submitted_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| palette_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| quick_open_results_p95 | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| multi_caret_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| find_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| find_results_p95 | 50 ms | NOT RUN | NOT RUN | NOT RUN |
| signature_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| usage_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| symbol_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| structure_results_p95 | 150 ms | NOT RUN | NOT RUN | NOT RUN |
| completion_keystroke_p95 | 10 ms | NOT RUN | NOT RUN | NOT RUN |
| completion_filter_p95 | 50 ms | NOT RUN | NOT RUN | NOT RUN |

The two completion rows require **3/3** met batches. Completion uses checker.ts
at line 1481 inside createTypeChecker, seed a, a real manual list of at least
1000 underlying items and alternating d/Backspace while the query stays
nonempty. Phase 1 needs at least 100 key-to-matching-version submitted-frame
samples and popup visibility on at least 90% of sampled frames. Phase 2 keeps
a separate bucket, waits for each ranked query revision to paint, and needs at
least 100 unique correct-revision samples, each within its 1 s deadline.
Missing, duplicate, wrong-revision or incomplete phases are failures; superseded
filter jobs in phase 1 are permitted. Neither phase is inferred from UNIT tests.

Earlier picker, multi-caret, find and language-feature rows retain their
approved acceptance rules. A row previously met 3/3 may not be missed in two
or more of the three current batches. Existing M1 misses (`input_frame_max`,
the three scroll rows and `closed_tabs_resident_over_idle`) remain reported
without being treated as new regressions. Completion acceptance and all
continued-acceptance/no-regression decisions are **not evaluated** here.
Preserve every attempt and comparator table. One full three-batch re-run is
allowed; if a gated row still fails afterward, stop and retain all six tables.
A product defect, driver crash or comparator bug is a failure, never NOT RUN.
No target or fixture pin is relaxed.

### PR-6 informational measurement slots

All five CL.5 readings are absent for the same CL.6 standing-deferral reason.
Server response and resolve times never gate.

| Metric | Report threshold / endpoint | pr6-a | pr6-b | pr6-c |
|---|---|---|---|---|
| completion_response_ms | 500 ms; request to answer | NOT RUN | NOT RUN | NOT RUN |
| completion_show_ms | 16 ms; answer to submitted list paint | NOT RUN | NOT RUN | NOT RUN |
| completion_accept_ms | 16 ms; resolved-row accept to submitted paint | NOT RUN | NOT RUN | NOT RUN |
| completion_resolve_ms | 500 ms; resolve request to answer | NOT RUN | NOT RUN | NOT RUN |
| completion_doc_show_ms | 16 ms; resolve answer to submitted documentation paint | NOT RUN | NOT RUN | NOT RUN |

Earlier caret/find/replace/hover/language informational readings are also
NOT RUN for these three slots. No 10/16/50/250/500/1000 ms informational
comparison, apply/undo duration, match count, server CPU or memory observation
is inferred. The 10 ms completion-keystroke and 50 ms completion-filter targets
and all 16/500 ms CL.5 comparisons remain unevaluated. Physical-key p95,
Gõ Nhanh/Telex, ⌃Space and candidate-window behavior remain pending-user in
[the PR-6 visual record](visual-review.md#pr-6-completion-review--2026-11-24).

## PR-P record — 2026-11-25, formal batches NOT RUN

The final PR-P release was built at source
`714fa7c73b122e2daf136a66fda37520f76adb7e`. The archived executable is
`<plans>/reports/cook-b52-evidence/prp-final-tempest`.
Its SHA-256 was
`44c4d108c6557e0f30543db3ac8962197d0b75684e55a616bf7e5fdd5f4fa9f5`
before and after the read-only preflight. The build record and full
preflight inventory are in the same evidence directory.

The built-in Color LCD (3024 × 1964 Retina) was main and reported no fixed
refresh rate. The DELL P2425H was secondary at 1920 × 1080, 100 Hz. The
DELL P2319H was secondary at 1920 × 1080, 60 Hz. The three formal slots
are deferred to the final M2 review and carry the display reason.

| Formal slot | Status |
|---|---|
| prp-a | NOT RUN (deferred to final review; display) |
| prp-b | NOT RUN (deferred to final review; display) |
| prp-c | NOT RUN (deferred to final review; display) |

### Formal measurements

All 33 approved limits are listed in target-file order. Each `NOT RUN`
cell inherits both reasons above and contributes no reading or verdict.
First-acceptance rows require 3/3 at their limit. Regression rows have a
measured 3/3 record in the [M1 final set](#latest-final-record--2026-11-19)
and allow at most one miss in the current three batches. Reported M1
misses stay visible. The physical-key row remains pending user input.

| Metric | Limit | PG class | prp-a | prp-b | prp-c |
|---|---|---|---|---|---|
| `folder_interactive` | 400 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `folder_over_sample` | 50 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `folder_listings_before_interactive` | 1 count | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `huge_directory_expand` | 250 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `input_frame_max` | 50 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `checker_open` | 150 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `typescript_open` | 300 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `minified_open` | 300 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `huge_open` | 800 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `checker_coloured` | 3000 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `typescript_coloured` | 10000 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `scroll_frame_p95` | 10 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `scroll_frame_max` | 20 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `scroll_ticks_missed` | 1 percent | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `idle_resident` | 300 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `idle_resident_over_sample` | 30 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `source_tabs_resident` | 700 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `performance_tabs_resident` | 1200 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `closed_tabs_resident_over_idle` | 100 MB | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `tsserver_memory_default` | 4096 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `keystroke_submitted_p95` | 10 ms | Pending user · physical keys | NOT RUN | NOT RUN | NOT RUN |
| `palette_keystroke_p95` | 10 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `quick_open_keystroke_p95` | 10 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `quick_open_results_p95` | 150 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `multi_caret_keystroke_p95` | 10 ms | First acceptance · PR-3 | NOT RUN | NOT RUN | NOT RUN |
| `find_keystroke_p95` | 10 ms | First acceptance · PR-4 | NOT RUN | NOT RUN | NOT RUN |
| `find_results_p95` | 50 ms | First acceptance · PR-4 | NOT RUN | NOT RUN | NOT RUN |
| `signature_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `usage_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `symbol_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `structure_results_p95` | 150 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `completion_keystroke_p95` | 10 ms | First acceptance · PR-6 | NOT RUN | NOT RUN | NOT RUN |
| `completion_filter_p95` | 50 ms | First acceptance · PR-6 | NOT RUN | NOT RUN | NOT RUN |

### Deferred smokes and diagnosis

The latest completion and `perf-lsp` smoke requests stopped before
launch when the guard could not determine the Color LCD cadence. Their
native reruns, the scroll and closed-tab RSS diagnosis (B50), and the
conditional provisional changes (B51) are deferred with the display
reason. CP-PB's verdict for both diagnoses is **no ship, cause not
established**. The M1 scroll and RSS limits still apply. No provisional
candidate was committed, so there is no candidate-specific confirmatory
gate or revert.

The earlier separate snippet smoke on GIGABYTE G24F main at 60 Hz recorded
100 carets and 100 matched strokes. The informational readings were
4.524 ms keystroke p95, 7.755 ms accept, and 2.674 ms Tab. These belong to
the earlier B49b release; all three formal slots have no snippet readings.

The final review is a maintainer step that uses records outside the repository,
and contributors do not need to run it.
For the final review, make the DELL P2425H the main display at 100 Hz.
The PR-P section of
`<plans>/261119-1733-m2-daily-coding/manual-checks.md`
has the smoke, diagnosis and formal set commands, attempt-counting rules,
and A/B thresholds. There is one full re-run available after a complete,
valid set fails. If a later pixel check uses a 2× display, retain the
untouched PNGs and capture metadata and record the actual scale and
pixel dimensions.

## PR-7 folding performance record

The post-merge release used for the folding captures was built at
`db721a3`. The frozen `target/release/tempest` SHA-256 was recorded before
the measurement slots.

```text
2ac79a46c7bcbd8e83dab2d376734527e98e13e07d0bc8a24522ec654bbb1fba
```

The display precheck found GIGABYTE G24F main at 60 Hz. The DELL P2425H
was unavailable. Performance requires the **DELL P2425H as main at
100 Hz**. The 2× screenshot slot has its own setup in the
[folding visual record](visual-review.md#pr-7-folding-review--2026-11-26).

### Formal three-batch set

| Formal slot | Status |
|---|---|
| pr7-a | NOT RUN (deferred to final review), display requirement unmet |
| pr7-b | NOT RUN (deferred to final review), display requirement unmet |
| pr7-c | NOT RUN (deferred to final review), display requirement unmet |

All 33 approved rows follow [the target file](../scripts/perf-targets.txt)
in order. Each cell inherits the deferral and display reasons above.
The [PR-P accounting rules](#formal-measurements) carry forward. First
acceptance requires 3/3, the measured M1 regression rows allow one miss in
three, and the existing M1 misses are reported as such. Physical-key
latency stays pending user input.

| Metric | Limit | Class | pr7-a | pr7-b | pr7-c |
|---|---|---|---|---|---|
| `folder_interactive` | 400 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `folder_over_sample` | 50 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `folder_listings_before_interactive` | 1 count | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `huge_directory_expand` | 250 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `input_frame_max` | 50 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `checker_open` | 150 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `typescript_open` | 300 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `minified_open` | 300 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `huge_open` | 800 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `checker_coloured` | 3000 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `typescript_coloured` | 10000 ms | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `scroll_frame_p95` | 10 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `scroll_frame_max` | 20 ms | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `scroll_ticks_missed` | 1 percent | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `idle_resident` | 300 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `idle_resident_over_sample` | 30 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `source_tabs_resident` | 700 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `performance_tabs_resident` | 1200 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `closed_tabs_resident_over_idle` | 100 MB | Reported M1 miss | NOT RUN | NOT RUN | NOT RUN |
| `tsserver_memory_default` | 4096 MB | Regression · M1 | NOT RUN | NOT RUN | NOT RUN |
| `keystroke_submitted_p95` | 10 ms | Pending user · physical keys | NOT RUN | NOT RUN | NOT RUN |
| `palette_keystroke_p95` | 10 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `quick_open_keystroke_p95` | 10 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `quick_open_results_p95` | 150 ms | First acceptance · PR-2 | NOT RUN | NOT RUN | NOT RUN |
| `multi_caret_keystroke_p95` | 10 ms | First acceptance · PR-3 | NOT RUN | NOT RUN | NOT RUN |
| `find_keystroke_p95` | 10 ms | First acceptance · PR-4 | NOT RUN | NOT RUN | NOT RUN |
| `find_results_p95` | 50 ms | First acceptance · PR-4 | NOT RUN | NOT RUN | NOT RUN |
| `signature_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `usage_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `symbol_keystroke_p95` | 10 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `structure_results_p95` | 150 ms | First acceptance · PR-5 | NOT RUN | NOT RUN | NOT RUN |
| `completion_keystroke_p95` | 10 ms | First acceptance · PR-6 | NOT RUN | NOT RUN | NOT RUN |
| `completion_filter_p95` | 50 ms | First acceptance · PR-6 | NOT RUN | NOT RUN | NOT RUN |

### Post-merge informational reading

Run `scripts/perf.sh pr7-post-merge perf-fold perf-file` once when the
display guard permits. Compare the warm second-run readings and retain
the attempt logs from both runs. Use the same frozen release for the
fold workload and its unfolded `perf-file` companion.

| Scenario or reading | Comparison threshold | Status |
|---|---|---|
| `perf-fold` post-merge workload | Fold workload oracle | NOT RUN (display) |
| `fold_scroll_frame_p95` | 10 ms, informational | NOT RUN (display) |
| `fold_keystroke_p95` | 10 ms, informational | NOT RUN (display) |
| `perf-file` post-merge companion | Existing file rows | NOT RUN (display) |

The display precheck stopped this slot before launch. A product defect,
workload rejection, driver error or comparator error is a failure. If
either valid fold p95 exceeds 10 ms, record it and stop for investigation.
The two fold metrics remain informational under the existing ruling.
Promotion to gated rows is pending in the final M2 manual checklist.

## Git views

Run `scripts/perf.sh <label> perf-git` on the frozen release with the native
display guard active. The scenario opens the pinned `src/compiler/checker.ts`
and creates a comparison base in memory by replacing every line whose
zero-based index is 25 modulo 50. It types 100 keystrokes in the middle of the
file and waits for the real marker background task to settle. The fixture on
disk stays clean.

The workload requires a complete record, at least 1,000 markers before and
after typing, at least 100 submitted keystroke samples and at least one
completed background recompute after typing starts.

| Reading | What it measures | Threshold |
|---|---|---|
| `marker_keystroke_p95` | Input to submitted frame with the change lane present | Report above 10 ms |
| `marker_recompute_ms` | p95 background buffer conversion and marker classification time | Informational |

The driver opens the same in-memory pair in a diff tab after the marker phase.
It requires 1,000 hunks, 50,000 rows per layout and 300 submitted frames with
a new scroll position per layout.

| Diff reading | What it measures | Threshold |
|---|---|---|
| `diff_open_ms` | Open request to the first submitted frame containing diff rows | Report above 500 ms |
| `diff_scroll_frame_p95` | Draw start to submission while scrolling side by side | Report above 10 ms |
| `diff_unified_scroll_frame_p95` | Draw start to submission while scrolling in unified mode | Report above 10 ms |

The merge phase calls `open_perf_merge_view`, which uses
`MergeTab::from_perf_source` to build a three-way merge from the same pinned
buffer in memory. It requires at least 200 conflict chunks and at least 300
submitted frames with a new result scroll position and matching side panes.

| Merge reading | What it measures | Threshold |
|---|---|---|
| `merge_scroll_frame_p95` | Draw start to submission while scrolling the real result editor and both side panes | Report above 10 ms |

All six readings are informational.

## Search and usages views

Run `scripts/perf.sh <label> perf-find-tree` with the frozen binary, pinned TypeScript v5.9.3 fixture, and a main display with a known refresh rate. The driver opens `src/compiler/checker.ts`, invokes Find in Files, sets the mask to `tests/cases/conformance/**/*.ts`, and types the literal `function`. At commit `c63de15a992d37f0d6cec03ac7631872838602cb`, a case-insensitive fixed-string count over those files finds 9,753 hits in 2,077 files.

After the final result count is submitted, the driver collapses and expands the tree, presses Page Down 50 times, then collapses and expands again. Each navigation sample requires a submitted frame with a changed scroll offset. Each expansion sample requires a submitted frame with a changed visible row count. A valid record has a completed workload, at least 5,000 matches in at least 300 files, and at least 50 scroll samples.

| Reading | Measurement | Report above |
|---|---|---|
| `find_tree_first_result_ms` | Last query keystroke to the first submitted frame with a result | 500 ms |
| `find_tree_search_ms` | Last query keystroke to the submitted final count | Informational |
| `find_tree_scroll_frame_p95` | Draw start to submission for Page Down | 10 ms |
| `find_tree_expand_all_ms` | Cmd-= to submission, worst sample | 16 ms |
| `find_tree_collapse_all_ms` | Cmd-- to submission, worst sample | 16 ms |

These rows are informational.

### Replace in Project preview

Run `scripts/perf.sh <label> perf-replace-preview` with the same frozen binary,
pinned TypeScript fixture and display. The driver opens Replace in Files,
loads the Find tree workload, types a five-character replacement, and clears
it. It repeats the cycle four times. The scenario only refreshes previews.

A valid record includes at least 5,000 matches and 20 samples. Each sample
ends at the first submitted frame showing the new preview.

| Reading | Measurement | Report above |
|---|---|---|
| `replace_preview_keystroke_p95` | Replacement keystroke to the submitted refreshed preview, p95 | 500 ms (informational) |

### Find Usages

Run `scripts/perf.sh <label> perf-usages` with the frozen binary, the pinned
TypeScript v5.9.3 fixture, and a main display with a known refresh rate. The
driver opens `src/compiler/checker.ts`, goes to the `getTypeOfSymbol`
declaration, and warms tsserver with a hover request before pressing ⌥F7.
At the fixture pin, the identifier appears 175 times in the checker source.
A valid run must show at least 100 references in the submitted Find tree.

| Reading | Definition | Report above |
|---|---|---|
| `usages_response_ms` | Time from dispatch to the decoded references answer. | 500 ms |
| `usages_tree_ms` | Time from the answer through classification to the first submitted frame of its results tree. | 100 ms |

Both readings are informational. A warm-up or references timeout yields
`NOT MEASURED` with the reason. Track the first-page cost for the usages
popup if `usages_tree_ms` exceeds 100 ms on the pinned fixture.

### Search Everywhere

Run `scripts/perf.sh <label> perf-search-everywhere` with the frozen
binary, pinned TypeScript v5.9.3 fixture and a main display with a known
refresh rate. The driver dispatches Search Everywhere, then types
`checke` one keystroke at a time in Files and All, clearing the query
between tabs. Three rounds produce 18 keystroke and 18 results samples per
tab. A keystroke sample ends at the first submitted frame that shows the new
query in the same popup and tab, even while results are loading. The driver
waits for each query's settled results to reach submission with a non-empty
file index before typing the next key. The All results sample includes project
text search once its section is eligible.

| Reading | Measurement | Report above |
|---|---|---|
| `search_everywhere_open_ms` | Action dispatch to the first submitted popup frame | 100 ms |
| `search_everywhere_files_keystroke_p95` | Keystroke to the first submitted frame showing the new Files query, p95 | 16 ms |
| `search_everywhere_all_keystroke_p95` | Keystroke to the first submitted frame showing the new All query, p95 | 16 ms |
| `search_everywhere_files_results_p95` | Keystroke to the submitted settled Files results, p95 | 16 ms |
| `search_everywhere_all_results_p95` | Keystroke to the submitted settled All results, p95 | 16 ms |

All five readings are informational.

## Debug variables tree

Run `scripts/perf.sh <label> perf-debug-vars` on the frozen release. The
scenario scrolls the Debug dock's Variables list with 50 expanded objects and
99 fields per object, for 5,000 visible rows. It builds the objects in memory
and runs without a debug adapter.

The driver records 300 submitted frames with a changed scroll position.
It then collapses 20 objects and reopens each one using the cached children.
Each expansion sample ends at the first submitted frame with the expanded
rows. The harness requires a complete record with at least 5,000 rows,
300 scroll samples and 20 expansion samples.

| Reading | What it measures | Threshold |
|---|---|---|
| `debug_vars_scroll_frame_p95` | Draw start to submission during Variables scrolling | Report above 10 ms |
| `debug_vars_expand_p95` | Cached expansion request to submission with the expanded rows | Report above 16 ms |

Both readings are informational.

## Test results tree

Run `scripts/perf.sh <label> perf-test-tree` on the frozen release. The
scenario builds 5,000 tests in 200 files in memory and scrolls the Tests
tool window. It records 300 submitted frames with a changed scroll position
and 50 batches of 25 streamed status events. Each apply sample ends when
the updated result tree is painted and submitted.

| Reading | What it measures | Threshold |
|---|---|---|
| `test_tree_scroll_frame_p95` | Draw start to submission during Tests scrolling | Report above 10 ms |
| `test_tree_apply_p95` | Status batch start to submission with the updated rows | Informational |

The harness requires a complete record with at least 5,000 tests, 200 files,
300 scroll samples and 50 apply samples. Both readings are informational.

## Refactoring and intentions

Run `scripts/perf.sh <label> perf-refactor` on the frozen release. The driver
opens the fixture README for the editor anchor, loads 5,000 synthetic actions
into the context actions popup, and presents Refactor Preview with 10,000 edit
rows across 500 in-memory file snapshots. The scene runs without a language
server. The open readings include building the UI models from the supplied
fixtures, and the preview reading excludes disk loading and edit resolution.

The driver alternates typing `p` and Backspace for 100 filter keystrokes. It
then measures 300 submitted frames with a changed scroll position in each list.
Open and filter samples end at the first submitted frame with the expected
rows. The harness rejects incomplete records and verifies workload and sample
counts before reporting readings.

| Reading | Measurement | Report above |
|---|---|---|
| `code_action_open_ms` | Popup request to the first submitted action rows | 100 ms |
| `code_action_filter_keystroke_p95` | Filter keystroke to submitted matching rows, p95 | 10 ms |
| `code_action_scroll_frame_p95` | Draw start to submission while scrolling actions, p95 | 10 ms |
| `refactor_preview_open_ms` | Preview request to the first submitted edit rows | 500 ms |
| `refactor_preview_scroll_frame_p95` | Draw start to submission while scrolling preview edits, p95 | 10 ms |

All five readings are informational and appear as `NOT MEASURED` when the
scenario is omitted.

## Problems tree

Run `scripts/perf.sh <label> perf-problems-tree` on the frozen release. The
Problems dock opens Project Errors with 200 expanded file groups of 50
diagnostics each. The driver advances by the list's viewport height and
records 300 submitted frames that move the viewport. It then returns to
the first file and replaces that file's 50 diagnostics in one publish.

| Reading | What it measures |
|---|---|
| `problems_tree_scroll_frame_p95` | Draw start to submission for the paging frames |
| `problems_tree_update_ms` | Diagnostic batch arrival to submission of the updated list |

The harness requires a completed record with all 200 expanded groups,
10,000 diagnostic rows, 300 paging samples and one update sample. Both
readings are informational.

## JSON validation

Run `scripts/perf.sh <label> perf-json-validate` with the frozen binary. The
driver loads a roughly 5,000-line JSON document and a package-lock-shaped
document just above 2 MiB. It applies 20 edits to each loaded buffer and
waits for the corresponding diagnostics after every edit. The large fixture
exercises syntax-only validation.

| Reading | Measurement |
|---|---|
| `json_validate_p95` | Job spawn to diagnostic publication for the 5,000-line document. Report above 50 ms. |
| `json_validate_large_p95` | Job spawn to diagnostic publication for the large document. Report above 50 ms. |
| `json_validate_ui_p95`, `json_validate_large_ui_p95` | Time in the foreground sync and diagnostic ingress per edit. |

All readings are informational. Spawn-to-publication excludes the debounce.

## Breakpoints list

Run `scripts/perf.sh <label> perf-debug-breakpoints` with the frozen binary.
The driver populates the Breakpoints tab with 5,000 line breakpoints across
200 files in memory. It records 300 submitted frames with a changed list scroll
position, then 20 submitted changes from collapsing and expanding the Exception
Breakpoints group. The harness requires the workload counts and both sample
sets before reporting a complete run.

| Reading | What it measures | Threshold |
|---|---|---|
| `debug_breakpoints_scroll_frame_p95` | Draw start to submission during Breakpoints list scrolling | Report above 10 ms |
| `debug_breakpoints_toggle_p95` | Group collapse or expand request to submission with the requested state | Report above 16 ms |

## Debug console

Run `scripts/perf.sh <label> perf-debug-console` with the frozen binary. An
in-memory debug session streams 15,000 lines in batches of 50, including split
lines and one 200,000-character line. Fifty object entries each receive an
immediate three-child reply. The workload exercises the 10,000-row cap and
then alternates between the top and bottom of the Console list.

| Reading | What it measures | Informational threshold |
|---|---|---|
| `debug_console_stream_frame_p95` | Draw start to submission for a frame that paints a new batch | Report above 10 ms |
| `debug_console_scroll_frame_p95` | Draw start to submission for a frame that paints the requested scroll position | Report above 10 ms |

A valid record has at least 10,000 retained rows, 50 object entries, 200
streaming samples and 300 scrolling samples. Streaming permits at most one
index rebuild per object entry. Both readings are informational.

## Debug attach picker

Run `scripts/perf.sh <label> perf-debug-attach-picker` with the frozen binary.
The driver opens the picker with 5,000 synthetic Node inspector rows supplied
in memory. It types `work` one character per frame, then clears the query
and waits for the unfiltered list to paint. Five passes yield 20 filter samples.
Each sample requires the pinned typed target row to paint in the submitted frame.

| Reading | What it measures | Informational threshold |
|---|---|---|
| `debug_attach_picker_open_ms` | Picker open request to first submitted paint with all 5,000 process rows available | Report above 100 ms |
| `debug_attach_picker_filter_p95` | Character insertion to submitted paint with the updated query | Report above 16 ms |

A valid record has at least 5,000 process rows, one open timing, and 20
filter timings. Both readings are informational.

Both readings are informational.

## Structure and breadcrumbs

Run `scripts/perf.sh <label> perf-structure-nav` with the frozen binary. The
driver opens a TypeScript buffer under the disposable `ts-sample` copy with
50,000 one-line functions and builds the outline from those same functions in
memory. The measurement owns the outline for that document. An outbound
`textDocument/documentSymbol` request for its URI in the LSP log fails the run.

The typing phases use 100 keys each in the same buffer, first with Structure
and breadcrumbs hidden, then with both visible and Autoscroll enabled. The
scroll phase requires 300 submitted frames with a changed list offset. The
driver also sends 100 filter keystrokes and 100 Down-arrow steps.

| Reading | What it measures | Report above |
|---|---|---|
| `structure_window_scroll_frame_p95` | Draw start to submission while the 50,000-symbol tree scrolls | 10 ms |
| `structure_window_filter_results_p95` | Filter key to adoption of the requested results, confirmed by a submitted tree paint | 150 ms |
| `structure_window_apply_ms` | Foreground adoption of the prebuilt 50,000-symbol tree | 16 ms |
| `structure_nav_keystroke_p95` | Editor key to submission with the edit, Structure and breadcrumbs painted | 10 ms |
| `breadcrumbs_caret_p95` | Down-arrow key to submission with the new caret's crumb painted | 10 ms |
| `structure_nav_keystroke_delta_p95` | Typing p95 with both surfaces visible minus typing p95 with both hidden | 2 ms |

The Call Hierarchy phase opens the bottom dock and loads 5,000 generated
callers through the normal session. It times adoption from just before
`Session::loaded` through the first submitted paint with the full tree. It
then scrolls the dock list for 300 submitted frames with a changed offset.

The Recent Locations phase opens the popup through the workbench with 50
history entries. Twenty-five locations use the open buffer and twenty-five
use closed `stress/entry-*.ts` files in the fixture copy. The timer runs from
the open request to the first submitted popup paint with all snippets ready,
including the background disk reads.

| Reading | What it measures | Report above |
|---|---|---|
| `call_hierarchy_scroll_frame_p95` | Draw start to submission while the 5,000-caller tree scrolls | 10 ms |
| `call_hierarchy_adopt_ms` | Applying the caller list to the first submitted frame with the full tree | 16 ms |
| `call_hierarchy_expand_ms` | `NOT MEASURED` because expansion is server-bound and the workload runs in memory | |
| `recent_locations_open_ms` | Popup open to submission with all 50 snippets ready | 100 ms |

The harness validates the completed workload, row counts, disk snippet count
and minimum sample counts. All readings are informational and appear as
`NOT MEASURED` when the scenario is omitted.

## Inlay hints

Run `scripts/perf.sh <label> perf-inlay` with the frozen binary. The driver
opens an in-memory TypeScript buffer of 20,000 calls. A seeded source supplies
a parameter hint and a type hint per row in each requested window. The driver
waits for a submitted frame with hints on every visible row, scrolls through
300 submitted frames with a changed first row, then sends 100 alternating
insert and Backspace keystrokes inside a call. Each keystroke must reach a
submitted paint of the edited revision.

| Reading | What it measures | Report above |
|---|---|---|
| `inlay_scroll_frame_p95` | Draw start to submission while scrolling the hinted buffer | 10 ms |
| `inlay_keystroke_p95` | Key dispatch to submission while edits shift the hints | 10 ms |

The harness checks for a completed workload, the minimum sample counts and
visible hints on every sample. It rejects any sample where display layout
shapes more inlay labels than the viewport contains hints. Both readings are
informational and appear as `NOT MEASURED` when the scenario is omitted.

The readings cover layout, paint and edit-driven hint shifts. Server response
time and the cost of applying asynchronous replies fall outside this workload.

## Editor view

Run `scripts/perf.sh <label> perf-editor-view` with the frozen binary and the
clean, pinned TypeScript fixture. The driver scrolls and edits
`src/compiler/checker.ts` through the editor and keeps the typing changes in
memory. It starts the aids scroll inside `createTypeChecker`, then runs the
split, wrap and column phases with the aids off. Earlier perf workloads keep
indent guides and sticky lines off, so the guides and sticky lines reading
here is the one that measures their cost.

| Reading | What it measures | Report above |
|---|---|---|
| `wrap_scroll_frame_p95` | Draw start to submission for 300 scroll frames with soft wrap on | 10 ms |
| `wrap_keystroke_p95` | 100 insertion keys from a continuation row to submission with the resulting edit | 10 ms |
| `wrap_rewrap_ms` | Window resize request to the first submitted `perf/min.js` paint at the narrower text width. That paint measures only the rows around the viewport; later frames complete the rest | 16 ms |
| `guides_sticky_scroll_frame_p95` | Draw start to submission for 300 scroll frames with indent guides and sticky headers painted | 10 ms |
| `column_block_keystroke_p95` | 100 insertion keys on a 500-line block to submission with the resulting edit | 10 ms |
| `split_scroll_frame_p95` | Draw start to submission for 300 scroll frames in one of two panes showing the same file | 10 ms |

The rewrap workload opens the prepared `fixtures/ts-sample/perf/min.js` from
the source checkout. It must open in Normal mode and already have continuation
rows before the driver reduces the window width by 20%. A width change
measures the top text's line, the visible rows and one screen of margin on the
first frame. Each later frame measures up to 128 KiB of the remaining lines
until the map is complete, and the top text stays in place as rows land above
it. The reading therefore covers the synchronous part only. A rewrap above
16 ms means the visible window itself is too slow to measure. The continuation
count is taken from the rows measured when the driver checks it. The harness
checks the continuation count, completion marker and sample minimums. All six readings are
informational and appear as `NOT MEASURED` when the scenario is omitted.

## Local History and Recent Changes

Run `scripts/perf.sh <label> perf-history` with the frozen release binary.
The driver builds revision and Recent Changes lists in memory. It scrolls the
actual virtualized History list and records 300 submitted frames with a changed
scroll position. The external-change phase queues 20 synthetic watcher batches
through the History recorder and measures the foreground handoff. The worker
records the paths in an isolated store. The VCS phase uses a temporary local
Git worktree and times the same capped snapshot used before Checkout and Update.

| Reading | Workload and statistic | Report above |
|---|---|---|
| `history_list_rebuild_ms` | Rebuild from 5,000 file revisions, p95 of 20 samples | 16 ms |
| `history_list_scroll_frame_p95` | Draw start to submission across 300 changed scroll frames, p95 | 10 ms |
| `recent_changes_filter_ms` | Filter rows built from 10,000 project events, p95 of 20 samples | 16 ms |
| `history_external_snapshot_ui_ms` | Hand off 5,000 external changes to the worker, p95 of 20 samples | 4 ms |
| `history_vcs_snapshot_ms` | Snapshot 1,000 untracked candidates, including Git status, capture of 500 files and recording the omitted count | — |

All five readings are informational. The harness requires a completed workload
and all sample sets. Compile TypeScript uses the existing Problems tree rows.

## Edit assist

Run `scripts/perf.sh <label> perf-edit-assist` with the frozen binary, the
pinned TypeScript checkout and the prepared `fixtures/ts-sample` fixture. The
driver opens `perf/huge.js` from the source checkout and inserts the word-cycle
candidates in memory. It opens the copied `stress/` directory as the project so
its 5,000 TypeScript files are eligible for the chooser. One file is the source,
leaving 4,999 destinations after the chooser removes it.

| Reading | What it measures | Report above |
|---|---|---|
| `word_expansion_press_p95` | 100 Option-slash presses to submission with the expanded word | 10 ms |
| `word_expansion_exhaust_ms` | One expansion handler call for a prefix with no match within the scan budget | 100 ms |
| `paste_history_filter_keystroke_p95` | 100 keys alternating between one match and zero matches to submission with the current query's results | 10 ms |
| `paste_history_scroll_frame_p95` | Draw start to submission for 300 frames that move the full history list | 10 ms |
| `move_chooser_filter_keystroke_p95` | 100 keys to submission with the current query's matches over 4,999 TypeScript destinations | 10 ms |

The history fixture seeds 2,000 distinct 64 KiB entries in memory. The filter
checks each entry's bounded search prefix. The first query warms the search keys
before sampling. The scenario uses the fixed pasteboard probe and leaves the
system clipboard and history store untouched. All five readings are
informational and appear as `NOT MEASURED` when the scenario is omitted.

## Large untracked folder

Run `sh scripts/prepare-large-untracked.sh`, then run
`scripts/perf.sh <label> perf-large-untracked` with the frozen release binary.
The generator works offline and creates `fixtures/large-untracked` with 27,600
untracked files, including logs and sparse binaries with format signatures.
The fixture has one empty Git commit and no `.gitignore`. The generator stores
a SHA-256 digest of sorted relative file paths and apparent sizes under
`.git/`. The runner recomputes it before launch. Move an older or drifted
fixture aside and rerun the generator to prepare a fresh copy.

The app starts with an isolated trust store and the Commit dock visible. It opens
`plans/README.md` and sends 100 keystrokes, alternating insertion and Backspace.
Edits stay in memory.
The driver requests background status refreshes during typing to cover short
scans on a warm cache.
The record requires the adopted 27,600-entry status and 100 submitted editor
edits, at least 10 of which must overlap a measured background Git status scan
between dispatch and presentation. Frame timings use overlap with the
draw-to-submission interval. Both app memory readings exclude the Git child
process, whose measured peak RSS was 18 MB.

| Reading | Measurement | Limit |
|---|---|---|
| `large_untracked_interactive` | Launch to handled input after the first submitted Project tree frame, as in `perf-open` | 400 ms |
| `large_untracked_peak_footprint` | macOS lifetime peak physical footprint of the app process, in decimal MB | 300 MB |
| `large_untracked_typing_frame_p95` | Draw start to submission for typing frames during Git status, nearest-rank p95 | 10 ms |
| `large_untracked_typing_frame_max` | Draw start to submission for the slowest typing frame during Git status | 20 ms |
| `large_untracked_typing_latency_max` | Key dispatch to presentation of the edited frame, slowest edit overlapping Git status | 50 ms |
| `large_untracked_peak_resident` | macOS lifetime peak resident memory of the app process, in decimal MB | 300 MB |

## Power Save typing

Run `scripts/perf.sh <label> perf-power-save` with the frozen binary. The
opt-in workload opens a generated 20,000-call TypeScript buffer and seeds
parameter hints, diagnostics and usage highlights. It alternates an insert
and Backspace for 100 keystrokes with Power Save off, then repeats the same
edits with Power Save on. Each sample runs from key dispatch to the first
submitted frame that painted the edited buffer revision.

| Reading | What it measures | Report above |
|---|---|---|
| `power_save_off_keystroke_p95` | Typing with parameter hints, TypeScript diagnostics and usage highlights visible | 10 ms |
| `power_save_on_keystroke_p95` | Typing with TypeScript diagnostics held and hints and usage highlights cleared | 10 ms |
| `ports_scan_ms` | Background scan that discovers all eight loopback listeners with Power Save off | 10 ms |
| `power_save_on_port_scans` | Automatic port scans started with Power Save on | 0 scans required |

The readings are informational and show `NOT MEASURED` when the workload
is omitted. The harness requires a completed record with 100 valid samples
in each phase, at least one port scan with Power Save off, and zero with Power Save on.
The editor workload uses a generated in-memory document and measures input
and rendering with each mode active. Server response times and Power Save
transition time are outside the measured phases.

## Git Log on 100,000 commits

Generate the fixture with `sh scripts/prepare-large-log.sh`, then run
`scripts/perf.sh <label> perf-git-log` on the frozen binary. The opt-in workload
requires a main display with a known refresh rate and has a 120-second process
budget. The isolated repository pins HEAD at
`7fa20df5d4cf0c127525d3d75a09d072587cf60b` and includes 37 authors and a merge
every 50 commits. The harness rejects a fixture that contains a commit graph.

The driver opens the Git window on Log, scrolls within its first 2,000 rows for
300 submitted frames, and then scrolls to the last loaded row to trigger each
successive page. The final submission must contain 100,000 loaded rows. Without
a commit graph, each `--topo-order --skip` page walks the whole history, so
`log_all_pages_ms` grows as the number of pages times the cost of a full walk.

| Reading | What it measures | Report above |
|---|---|---|
| `log_first_page_ms` | Log opening to the first submitted frame that painted commits | 1,000 ms |
| `log_scroll_frame_p95` | Draw start to submission for 300 frames with a changed scroll offset in the first page | 10 ms |
| `log_page_adopt_frame_p95` | Draw start to submission for the first frame that painted each of the 49 subsequent pages | 16 ms |
| `log_all_pages_ms` | Log opening to the first submission with all 100,000 rows loaded | |
| `log_rss_delta_mb` | App resident memory after the final submission minus the reading before Log opens, in decimal MB | 200 MB |

All five rows are informational. Both frame p95s use nearest rank.

## Web editor scrolling

Run `fixtures/web-sample/prepare.sh` to generate `perf/large.css`, then run
`scripts/perf.sh <label> perf-web` with the frozen binary. This opt-in scenario
opens the 20,000-rule fixture, waits for its first submitted highlighted frame,
then scrolls the editor vertically. The harness requires at least 300 submitted
scroll frames with valid timings.

| Reading | Measurement | Status |
|---|---|---|
| `web_css_scroll_frame_p95` | Draw start to frame submission during CSS editor scrolling, nearest-rank p95 | Informational |

The result shows `NOT MEASURED` when the scenario is omitted.

The same run opens the virtualized Structure tool window and scrolls its
20,000 rows. It then builds a cold project stylesheet index with three copies
of `perf/large.css` in the temporary fixture. The run requires all three
copies to be indexed and at least 300 submitted Structure frames with a changed
scroll offset.

| Reading | Measurement | Status |
|---|---|---|
| `web_outline_build_ms` | Tree-sitter parse and outline data construction for the 20,000-rule stylesheet | Informational |
| `web_structure_scroll_frame_p95` | Draw start to frame submission during Structure scrolling, nearest-rank p95 | Informational |
| `web_stylesheet_index_cold_build_ms` | Project walk and stylesheet extraction with an empty cache on a utility worker | Informational |

The editor scroll phase also samples 300 submitted frames that move the
viewport with visible colour swatches. After the Structure and index phases,
the driver types a hex digit and backspaces inside a displayed colour for 100
keys. The keystroke endpoint is the first submitted frame for the new document
version with visible swatches.

| Reading | Measurement | Status |
|---|---|---|
| `web_swatch_scroll_frame_p95` | Draw start to submission with visible swatches during CSS scrolling, nearest-rank p95 | Informational |
| `web_swatch_keystroke_p95` | Key input to submission with visible CSS swatches, nearest-rank p95 | Informational |

If either result exceeds its matching approved editor target of 10 ms,
propose a dedicated swatch target. The approved targets remain in
`scripts/perf-targets.txt`.

The picker phase drags the hue control for 300 submitted frames. Each sampled
frame paints the updated picker after one live document edit.

| Reading | Measurement | Status |
|---|---|---|
| `web_picker_drag_frame_p95` | Draw start to submission during live hue dragging, nearest-rank p95 | Informational |

The Tailwind phase opens the regular completion popup with 20,000 seeded
colour items. It measures 100 editor keystrokes that filter those items and
300 submitted frames that move the virtual list.

| Reading | Measurement | Status |
|---|---|---|
| `web_tailwind_completion_filter_p95` | Keystroke to submitted filtered list for a new query revision, nearest-rank p95 | Informational |
| `web_tailwind_completion_scroll_frame_p95` | Draw start to submission for frames with changed list offset, nearest-rank p95 | Informational |

If filter p95 exceeds the existing 50 ms completion target, propose a
dedicated Tailwind target.

The HTML phase alternates 50 opening-tag completions with 50 edits that
mirror a tag name in `perf/large.html`. Each sample requires a submitted
frame with the resulting tag pair.

| Reading | Measurement | Status |
|---|---|---|
| `web_tag_keystroke_p95` | Tag keystroke to the first submitted frame for the resulting document version, nearest-rank p95 | Informational |

The Emmet phase presses Tab 100 times in `perf/large.html`. Fifty presses
expand `div.foo`, and fifty fall through to indentation.

| Reading | Measurement | Status |
|---|---|---|
| `web_emmet_tab_p95` | Tab to the first submitted frame with the expected expansion or indentation, nearest-rank p95 | Informational |

## Inline debugger values

Run `scripts/perf.sh <label> perf-inline-values` on the frozen release.
The in-process workload opens a 400-line JavaScript function, supplies 200
variables through injected debugger replies, then records 100 stop-to-submission
samples and 300 submitted scroll frames. The harness requires a complete record
with at least those counts.

| Reading | What it measures | Threshold |
|---|---|---|
| `inline_values_step_p95` | Stop event to submission with the refreshed inline values | Report above 16 ms |
| `inline_values_scroll_frame_p95` | Draw start to submission while scrolling the labeled editor | Report above 10 ms |

Both readings are informational. The separate manual Chrome check covers
adapter latency on large bundles, which the injected replies bypass.

## Coverage tree and gutter

Run `scripts/perf.sh <label> perf-coverage` on the frozen release. The
in-process workload uses at least 20,000 files in 1,000 folders and a
20,000-line covered buffer. It publishes 20 prepared reports and records
300 submitted scroll frames each for the Coverage tree and the editor.
The harness requires a complete record with at least those counts.

| Reading | What it measures | Threshold |
|---|---|---|
| `coverage_tree_scroll_frame_p95` | Draw start to submission while scrolling the Coverage tree | Report above 10 ms |
| `coverage_apply_p95` | Prepared coverage event to submitted frame with the updated tree | Report above 16 ms |
| `coverage_gutter_scroll_frame_p95` | Draw start to submission while scrolling the covered editor | Report above 10 ms |

All three readings are informational.

## TODO tree

Run `scripts/perf.sh <label> perf-todo-tree` on the frozen release. The harness
opens an empty temporary project for each attempt. The driver writes 2,000
TypeScript files under `todo-stress/`, each with ten TODO comments, then opens
the TODO tool window in Project scope. The normal lazy index scans those
files, and the existing virtual list displays the results. The driver pages
through the list and records 300 submitted frames with changed scroll offsets.

| Reading | Measurement |
|---|---|
| `todo_tree_first_scan_ms` | First scan dispatch to the UI adopting the index snapshot |
| `todo_tree_open_to_frame_ms` | Opening TODO to submission of the first frame with all 20,000 hits available in the expanded list |
| `todo_tree_scroll_frame_p95` | Draw start to submission for 300 paging frames, nearest-rank p95 |
| `todo_tree_rss_delta_mb` | App resident memory after the last sampled page minus the reading just before opening TODO, in decimal MB |
| `todo_tree_hit_count` | Hit rows in the submitted expanded list, required to equal 20,000 |

File generation finishes before these measurements begin. All five readings
are informational and show `NOT MEASURED` when the scenario is omitted.

## Code Vision

The perf driver disables Code Vision, which is on by default, for
`perf-fold`, `perf-editor-view`, and `perf-postfix`. When the TypeScript
server returns the document outline, late lens rows rebuild the display map
and re-anchor the viewport to its top text line. This can change the fold
generation during `perf-fold`, shift the expected scroll offset in
`perf-editor-view`, and move the caret outside the viewport before the
`perf-postfix` completion popup is submitted.

Run `scripts/perf.sh <label> perf-code-vision` on the frozen release. The driver
writes a 5,000-line TypeScript fixture with 800 declarations into a fresh temporary
project and seeds the real Code Vision cache. It measures the same sequence of
300 scroll steps with lens rows enabled and disabled. It records the scheduler's
requests for the first cold viewport, including editor overscan, without sending
the requests to a language server.

| Reading | What it measures |
|---|---|
| `code_vision_scroll_frame_p95` | Draw start to submission for 300 moved editor frames with counts visible, nearest-rank p95 |
| `code_vision_scroll_frame_p95_off` | The same traversal with lens rows disabled |
| `code_vision_requests_per_screen` | Requests issued by the queue for the first cold viewport |
| `code_vision_lens_rows` | Total lens rows in the enabled display map, required to equal 800 |

These readings are informational. In a separate manual check, open a real
TypeScript project where references are slow. Scroll through declarations and
click a usage count while the background requests are active. Check request
latency, whether the editor keeps scrolling smoothly, and whether the popup
settles at the selected declaration.

### Navigation Bar dropdown

The opt-in `perf-navigation-dropdown` scenario opens the file crumb's dropdown
in a folder containing 5,000 files. The informational
`navigation_dropdown_open_to_frame_ms` row measures from opening the dropdown
through submission of the first frame with the full listing.

## Frameworks and packages

Run `scripts/perf.sh <label> perf-frameworks` for the opt-in frameworks and packages workload. Its measurements are informational.

The workload generates a 20,000-line Vue component in a temporary project. A record needs the cold split and parse timing, at least 300 submitted scroll samples and 100 submitted keystrokes in each typing phase.

| Row | Workload |
|---|---|
| `sfc_split_parse_ms` | Cold block split and grammar parses. |
| `sfc_vue_scroll_frame_p95` | Submitted editor frames while scrolling the generated component. |
| `sfc_vue_keystroke_p95` | Edit and syntax adoption time while typing inside the TypeScript block. |
| `sfc_vue_keystroke_template_p95` | Edit and syntax adoption time while typing above the script, shifting the script and style trees. |
| `vue_structure_build_ms` | Time to build the Structure outline for the generated 20,000-line Vue component. |
| `watchers_save_to_start_ms` | Time from saving a generated SCSS input to receiving the watcher tool's Started event. |
| `watchers_console_stream_frame_p95` | Nearest-rank p95 of 300 submitted Run console frames while streaming watcher output. |
| `alias_table_build_ms` | Cold discovery and static parsing of the generated Vite config. |
| `alias_completion_enumerate_ms` | Filter the entries of a generated 5,000-file alias target by a typed prefix. |
| `alias_reverse_usages_ms` | Find and confirm 100 alias imports in a generated 5,000-file project. |
| `npm_hints_cacache_cold_ms` | Cold lookup of 100 metadata entries in a generated npm cache with one 5 MiB packument. |
| `npm_hints_warm_recompute_ms` | Recompute the same 100 declarations after a buffer edit using the parsed cache summaries. |
| `npm_hints_keystroke_p95` | Nearest-rank p95 of 100 submitted keystrokes in the generated manifest with version pills visible. |
| `npm_hints_ready_p95` | Nearest-rank p95 from dispatch until the same 100 edits have a new document version, a submitted keystroke sample and npm readiness. |

## Python typing

Run `scripts/perf.sh <label> perf-python-typing` for the opt-in workload.
It generates a deterministic 10,000-line Python file in a fresh project
before sampling. The file contains classes, methods, decorators and docstrings.
Breadcrumbs and auto-indent are enabled. The driver's seeded scene flag disables
discovery, including when Python tools are present on the host PATH.

The driver repeats 50 pairs of typing `:` on an over-indented `else` clause
and pressing Enter. It checks clause alignment and suite indentation, waits
for current syntax highlighting after each edit, and waits for the updated
breadcrumb path after each pair. The driver sends each key from
`window.on_next_frame`, as the other editor typing workloads do. Each sample
measures key-down to submission of the editor frame that paints the edit.
The `python_keystroke_p95` row requires at least 100 valid submissions and
gates their nearest-rank p95 at **10 ms**.

## Rust

Run `sh fixtures/rust-sample/prepare.sh` to generate the 50,010-line Rust
fixture, then run `scripts/perf.sh <label> perf-rust` with the frozen release
binary. Each attempt opens a temporary untrusted copy of the fixture so
rust-analyzer stays stopped. The driver opens `perf/large.rs`, builds the
local outline, and shows Structure and symbol breadcrumbs. It submits 100
editor keystrokes and waits for Structure to adopt the result of each of
100 filter keystrokes. Dispatch each editor and Structure filter keystroke from
`window.on_next_frame` so the timings exclude the wait for the display-link
callback that receives the input.

| Reading | Measurement | Limit |
|---|---|---|
| `rust_keystroke_p95` | Nearest-rank p95 of 100 editor keystrokes through frame submission. | 10 ms (gate) |
| `rust_outline_build_ms` | Time to build the first local Rust outline. | Informational |
| `rust_structure_adopt_ms` | Time for Structure to adopt the local outline. | Informational |
| `rust_structure_filter_p95` | Nearest-rank p95 of 100 filter keystrokes through Structure's result adoption. | 150 ms (report only) |

The physical-key reading, `rust_physical_key_p95`, is pending a user run. Follow
the [controlled measurement procedure](#controlled-measurement-window) with a
fresh untrusted Rust fixture copy. Open `perf/large.rs` with Structure and
symbol breadcrumbs visible, wait for the outline, and make at least 100 edits
using physical keys with the ABC input source. Quit with Don't Save, verify the
fixture hash, and record the block 1 p95 against 10 ms for each of three runs.

## Agent Chat

Run `scripts/perf.sh <label> perf-agent-chat` with the frozen release binary.
The driver opens Agent Chat over a temporary project and uses an in-memory
500-row conversation. It sends 3,000 Markdown deltas from
`window.on_next_frame`. The reply includes 40 short code fences, a plain
fallback fence above the parser's byte cap, and a Rust fence near the cap
that grows by 1–5 ASCII characters per frame. The driver then alternates
between the top and bottom of the list for 300 scroll samples.

| Reading | Measurement |
|---|---|
| `agent_chat_stream_frame_p95` | Draw start to submission for frames that paint the streamed update, nearest-rank p95. |
| `agent_chat_scroll_frame_p95` | Draw start to submission for frames that paint a scroll step, nearest-rank p95. |
| `agent_chat_stream_frames_over_budget` | Number of submitted Agent Chat frames above 16.7 ms during streaming, including frames that paint a parser result between updates. |

A valid record needs at least 200 streaming samples and 300 scroll samples,
at least 500 retained items, a painted coloured tail in the near-cap phase,
and tail-follow throughout streaming. The parse and highlight counters must
both be zero on the render thread. The stream target is p95 ≤ 10 ms and zero
frames over 16.7 ms. Report scroll p95 above 10 ms and record any missed
stream target in the measurement findings.

# Native performance measurements

Build `cargo build --release -p tempest`, then run
`scripts/perf.sh <label> [perf-open perf-tree perf-file perf-memory perf-busy]`. The script requires the pinned,
clean TypeScript fixture. It records the current MAIN display and checks each
window's reported refresh interval against that display. The approved home-display
run uses GIGABYTE G24F at 60 Hz; targets remain 10/20 ms and 1% missed ticks. It runs each scenario
twice, reports the second run, and preserves both raw logs under
`target/perf/<label>/`; the comparison table is `target/perf/<label>.txt`.
A missed limit exits nonzero. Targets are approved data in
`scripts/perf-targets.txt`; do not adjust them to make a run pass.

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
measurement log. The pending definition request is added with definition navigation.

Lines above 10,000 bytes use 1,024-byte segments extended to a grapheme boundary.
Only visible segments plus one segment of overscan on either side are shaped.
The cached index retains source bytes, original tab columns and segment origins;
Plex Mono's ASCII cell and cached non-ASCII grapheme width probes establish the
origins without shaping offscreen segments. Local advances use the shaper's f32
arithmetic and segment origins accumulate in f64. Document version changes
invalidate the segment index. Opening a line builds this metadata once; scrolling
does not rescan its text.

`perf-memory` records the large fixture with the reference directory expanded
and ten real compiler source files open, then after all tabs close. On a sample
copy it opens `typescript.js`, `min.js`, and `huge.js`. Its closed-tab delta uses
that same process's initial interactive RSS. Each memory scenario is warmed and
read on the second run like the other scenarios.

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
included in the readings, not subtracted. Per-frame `window_focus` and two-second
machine snapshots preserve foreground and covered-window context. The Swift
metadata helper emits no window titles or screen content; its overlap percentage
is the union of higher normal-window bounding rectangles, an approximation of
occlusion rather than a pixel visibility guarantee. Load, kernel `ucomm` process
names, thermal state, and every warm/read attempt are retained. Other workloads
are not stopped automatically and a missed limit remains a miss.

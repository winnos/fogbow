# Native performance measurements

Build `cargo build --release -p tempest`, then run
`scripts/perf.sh <label> [perf-open perf-tree]`. The script requires the pinned,
clean TypeScript fixture and the main DELL P2425H at 100 Hz. It runs each scenario
twice, reports the second run, and preserves both raw logs under
`target/perf/<label>/`; the comparison table is `target/perf/<label>.txt`.
A missed limit exits nonzero. Targets are approved data in
`scripts/perf-targets.txt`; do not adjust them to make a run pass.

`TEMPEST_MEASURE=1` enables blocks 3–8 on stderr at normal application quit.
Unset means no measurement collection, journal polling, or diagnostic logger.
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

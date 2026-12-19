# Release candidate qualification design

## Current decision

Promotion is on hold. The
[requalification](../archive/2026-12-19-requalify-gpui-linux-latency/qualification.md)
passed every gate except G15-hard on nested niri. The candidate is within the latency budget
and the GTK keyed baseline drained below its feed floor, so that attempt left the rung
unmeasured. The diagnosis selected branch C. The owner chose C1 on 2026-12-19. The rule
below applies to the final matrix. Promotion stays on hold until that matrix certifies.

## Goals / Non-Goals

Goals: a certified matrix on the CI-built candidate of one revision, with `certified: true`,
`filter` `ALL`, 19 passing gate rows, and a record that names the revision, the candidate
SHA-256, every gate status and the CI run that built the candidate.

Non-Goals: a budget change, the production workload path, and any GPUI change.

## Decisions

### Diagnosis plan

Unscored probe runs in the container only. One probe sources `trial/fullapp/lib.sh`, starts
the workload feed with `V2RAY_RS_QUAL_STATS`, reads the stats file at 10 s and 70 s, samples
per-thread CPU from `/proc` at 1 Hz, and repeats the harness capture for the run length. The
matrix covers D0 (drain across every rung, no capture or input), D1 (capture load on nested
niri, with 4 and 8 CPUs), D2 (frame callbacks with `WAYLAND_DEBUG=1` on the app), D3 (main
thread CPU or blocked), D4 (Mesa driver and GDK renderer per rung) and L1 to L4 (outer
output refresh, `GSK_RENDERER`, outer sway renderer and capture rate). D5 runs an
instrumented GTK build from a disposable checkout only when D0 to L4 are inconclusive: feed
interval, slot cap and one consumer on nested niri and Xwayland. The candidate row on nested
niri is the positive control and must show 200 lines per second or more.

Classes: paced when frame callbacks per second stay within 15% of drain ticks per second and
main thread CPU stays below 70%. Cost-bound when main thread CPU is 90% or more and the drain
does not depend on frame callbacks. Starved when the drain reaches 100 lines per second with
capture off or with 8 CPUs. Mixed when none alone explains the drain.

### Branch rule

- **A (harness or environment)**: a lever from L1 to L4 or `QUAL_CPUS=8` gives GTK 100 lines
  per second or more and 50 updates per second or more with capture on, and the candidate
  keeps 200 lines per second and 100 updates per second under the same lever. Apply that
  lever to `trial/fullapp/` and record it as a deviation with the probe numbers.
- **B (GTK source build)**: D5 shows one consumer bounds the drain and no lever qualifies for
  A. Fix that consumer in `crates/ui/src/logs.rs` or `crates/ui/src/subscriptions/mod.rs`,
  keep line order and the 10,000-line cap, rebuild the keyed baseline and rerun the nested
  niri GTK row.
- **C (intrinsic)**: otherwise. The diagnosis selected C and found no harness or application
  fix. The owner chose C1 on 2026-12-19 instead of C2, which would have kept the hold without
  changing the scoring rule. C1 is the owner's scoring decision, not a harness fix.

### Saturated baseline

Declare the CPU threshold before the scored run: a mean of at least 90 % of one CPU over
the measure window. Read the GTK main-thread CPU time from `/proc/<pid>/task/<pid>/stat`.
If GTK drains fewer than 100 log lines/s or 50 probe updates/s and meets that threshold,
record the run as `saturated`. If the feed is below either floor and CPU is below 90 %,
the run stays `unmeasured`. Capture and reference validity checks do not change.

Keep five runs per build on each hardware backend. Every baseline run must be `pass` or
`saturated`. If any baseline run is saturated, retain its latency for reference only and
exclude it from the matched comparison. Set `relative` to `unmeasured` for the rung.
The latency verdict then uses only the unchanged absolute candidate criteria:

- Median injector-excluded p95 of at most 50 ms.
- Zero lost actions.
- At least 200 log lines/s and 100 probe updates/s.
- Capture interval p95 of at most 40 ms.

### Publication gate

`docs/qualification/v<version>.json` holds the harness `summary.json` verbatim plus a `ci`
object with the workflow, run id and tarball SHA-256. `scripts/check-qualification.py`
checks the report in order: missing, failed, partial and mismatched. Mismatched covers the
revision ancestor of `HEAD`, a diff outside `docs/qualification` and `openspec`, a gate
revision or digest that differs, and the executable SHA-256. The release workflow runs the
checker in a `qualification` job that `release` needs. A branch dispatch without a report
fails that job and skips `release` and `aur`.

### Run budget

Five scored runs per build on each hardware backend. Selftests, calibration and the
three diagnosis runs are not scored. A new candidate digest starts a new budget. A
harness fault costs its run; there is no replacement run without an approval, and an
approved replacement is recorded as a deviation.

## Risks / Trade-offs

- The keyed GTK probes measured 93.7 to 95.03 % mean main-thread CPU. That leaves 3.7
  percentage points between the lowest probe mean and the threshold.
- In a mixed batch, the measured GTK subset cannot fail the gate on relative latency.
  The record still lists that subset.
- There is no standalone scored rerun. C1 evidence comes from the `G15-hard` leg of the
  final matrix.
- The CI build is not reproducible. The tag run then publishes the artifact of the recorded
  run. The gate compares the candidate digest with the staged executable.
- A gate fails in the final matrix. The result is recorded as it is and the release stays
  blocked. No replacement run without owner approval.
- A doc change outside the two excluded directories lands after the recorded revision. The
  gate rejects the tag and the matrix runs again on the new revision.
- G17 runs `cargo clean` in the main checkout. It runs last in the session.

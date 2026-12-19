# Proposal

## Why

The full application requalification on 2026-12-18 failed. Niri measured 56.7 to 61.7 ms
against the 50 ms budget on 3 of 5 runs. The Xvfb rung failed its noise control. The
retained samples show that one action, the preferences page switch, carries a slow mode
at 53 to 64 ms and sets the p95. The corrected harness scores from the pre-injection
clock. On that clock the injector itself costs 31 to 64 ms per action on niri, so no
build can meet the budget with it. One niri run measured 3.7 s without a workload feed.

## What Changes

- Measure before fixing. One protocol trace, one workload ablation and one injector
  comparison on niri name the layer of the slow mode. None is a scored run.
- Fix the slow mode at the layer the trace names. The shell or the workload dispatch
  changes only when the trace shows the delay on the main thread.
- Correct the harness. Score single keys from the pre-injection clock. Use the FIFO
  injector on niri. Start a run only when the workload feed advances. Keep one failed
  run from ending a rung. Repair the Xvfb expand detector.
- Repeat G1 through G18 on one candidate with 5 scored runs per build on each hardware
  backend.
- Record the verdict under both clocks and link it to release task 2.2.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `linux-renderer-compatibility`: input latency evidence starts its clock before the
  injection, records the injector duration, and counts a run only when the workload feed
  runs for the whole window.

## Impact

- Code: `crates/ui/src/gpui_app/shell.rs`, `crates/ui/src/gpui_app/live.rs`,
  `crates/ui/src/qual_workload.rs`. Changes stay on development-profile workload paths,
  plus one render path in the preferences modal.
- Harness: `trial/fullapp/` in this change, copied from the archived change
  `2026-12-18-qualify-gpui-linux`. The archive is not edited.
- No new dependencies. No lockfile change. No production profile access.
- Publication of the GPUI release stays blocked until this change passes.

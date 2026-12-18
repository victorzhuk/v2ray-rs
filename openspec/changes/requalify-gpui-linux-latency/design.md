# Requalification design: close the latency gap

## Current decision

Measure first. The archived attempt shows which action is slow, not why. Three unscored
runs on niri name the layer. The fix follows the layer. Acceptance needs the complete
matrix, including both G15 legs, on one candidate digest.

## Goals / Non-Goals

Goals: median of five per-run p95 at most 50 ms on niri and Xwayland on the
pre-injection clock, at least 20% faster than the GTK median, zero lost actions, a
measured Xvfb rung, and a complete record.

Non-Goals: a budget change, a new renderer dependency, production workload paths, and
any claim from software rungs.

## Decisions

### Clock and injector

The latency clock starts before the injector delivers the key. The injector duration is
recorded per action. Each scored action is one key or one wheel click, so injector time
cannot exceed one key. Niri uses the same FIFO virtual keyboard as sway. Multi-key
actions split: `toggle` becomes `focus-next` and `activate`; the scroll action becomes
one stamp per wheel click. A run still scores at least 200 actions.

Evidence: the archived injector cost 31.5 ms per `wtype` call and 64.5 ms for Tab+Space.
The scroll action cost 264 ms of tool time. The archived Xwayland pass holds only on the
harness clock.

### Run readiness

A run starts after two workload snapshots at least 500 ms apart both advance. The run
report stores the feeder offset. The 200 lines/s and 100 updates/s floors stay and apply
to both builds.

Evidence: niri run 7 lost 3.7 s of feed and measured 195.6 lines/s. The feeder starts
only after the main window opens.

### One failed run does not end a rung

An unmeasured run is recorded and the loop continues. The summary reports the rung as
unmeasured when fewer than five runs per build pass. Nothing is averaged over a missing
run.

### Xvfb expand detector

Save the reference and the detected frame crop for the first three noise detections.
Then either learn live pixels over the same 30 s as the control or set each floor to
half of the step's calibration difference. One of the two, chosen from the crops.

### App fix selection

Commit lags the key by 40 ms or more: the page build is the cost. Reuse the active
preferences page across frames and drop the settings sync from the reopen path. The slow
mode is gone without load: batch workload ticks into one notify per frame, gated on the
workload flag. Commit follows the key within 10 ms and the frame is still late: no app
change, and the record names the compositor or the capture as the limit.

### Run budget

Five scored runs per build on each hardware backend. Selftests, calibration and the
three diagnosis runs are not scored. A new candidate digest starts a new budget. A
harness fault costs its run; there is no replacement run without an approval, and an
approved replacement is recorded as a deviation.

## Risks / Trade-offs

- Splitting actions changes the scored set. The budget values do not change. The GTK
  baseline is measured with the same actions.
- The page-switch fix may move cost to a later frame. The detector scores the first
  visible change, so a moved cost still shows in the activate step.
- GTK may not reach 200 lines/s on a rung. The rung then carries no relative verdict.
  The absolute criterion still decides the gate.

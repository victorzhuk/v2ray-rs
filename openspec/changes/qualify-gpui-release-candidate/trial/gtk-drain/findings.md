# GTK feed drain diagnosis

Date: 2026-12-19. Unscored rows only. Builds: GTK keyed baseline `8a8a2ba190d9`
(`$SCRATCH/bin/gtk-keyed/v2ray-rs`), GPUI candidate `c07d9e493c2f`
(`$SCRATCH/bin/candidate/v2ray-rs`). Image `v2ray-rs-qual:arch`, `--network none`,
render node `/dev/dri/renderD128`, no host socket. Each row is one 70 s window with
`V2RAY_RS_QUAL_WORKLOAD=1`. The feeder offers 208.3 log lines/s and 104.2 probe
updates/s. A build "drains" when it records what the feeder offers.

Positive control: `D0-niri` candidate records 208.3 lines/s and 104.2 updates/s.

## Rows

Evidence: `evidence/rows/<config>-<build>/record.json`, host logs
`evidence/gd-*.log.txt`.

| Row | Rung | Build | Condition | lines/s | updates/s | main CPU % | frame cb/s |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: |
| D0-niri | nested niri GPU | candidate | none | 208.3 | 104.2 | 24.8 | - |
| D0-niri | nested niri GPU | gtk | none | 208.3 | 104.2 | 18.2 | - |
| D0-xvfb | Xvfb | gtk | none | 208.3 | 104.2 | 17.6 | - |
| D0-sway-pixman | sway pixman | gtk | none | 208.3 | 104.2 | 22.7 | - |
| D0-sway-gpu | sway GPU | gtk | none | 208.3 | 104.2 | 18.8 | - |
| D0-xwayland | xwayland GPU | gtk | none | 208.3 | 104.2 | 17.5 | - |
| D1 | nested niri GPU | gtk | harness capture on (61.7 fps) | 208.3 | 104.2 | 24.2 | - |
| D1-cpus8 | nested niri GPU | gtk | capture on, `QUAL_CPUS=8` | 208.3 | 104.2 | 23.2 | - |
| D2-niri | nested niri GPU | gtk | `WAYLAND_DEBUG=1` | 208.3 | 104.2 | 18.1 | 42.8 |
| D2-sway | sway GPU | gtk | `WAYLAND_DEBUG=1` | 208.3 | 104.2 | 19.4 | 43.5 |
| L1-120 | nested niri GPU | gtk | outer output 120 Hz | 208.3 | 104.2 | 29.3 | - |
| L1-144 | nested niri GPU | gtk | outer output 144 Hz | 208.3 | 104.2 | 31.6 | - |
| L2-cairo | nested niri GPU | gtk | `GSK_RENDERER=cairo` | 208.3 | 104.2 | 35.9 | - |
| L2-gl | nested niri GPU | gtk | `GSK_RENDERER=gl` | 208.3 | 104.2 | 16.3 | - |
| L2-ngl | nested niri GPU | gtk | `GSK_RENDERER=ngl` | 208.3 | 104.2 | 16.6 | - |
| L2-vulkan | nested niri GPU | gtk | `GSK_RENDERER=vulkan` | 208.3 | 104.2 | 17.4 | - |
| L3 | nested niri GPU | gtk | outer sway pixman | unmeasured: app exited before the second sample | - | 92.8 | - |
| L4 | nested niri GPU | gtk | capture at 20 fps | 208.3 | 104.2 | 22.7 | - |
| D5-inject | nested niri GPU | gtk | measure-phase keyed input (4.2 taps/s), no capture | 89.7 | 44.8 | 95.0 | - |
| D5-inject-capture | nested niri GPU | gtk | keyed input, capture on | 138.0 | 69.0 | 93.7 | - |
| D5-inject-cpus8 | nested niri GPU | gtk | keyed input, `QUAL_CPUS=8` | 95.4 | 47.7 | 93.7 | - |
| D5-inject-capture | nested niri GPU | candidate | keyed input, capture on | 208.3 | 104.2 | 19.1 | - |

The keyed input replays the measure-phase plan from `latency_analyze.py` (`PERIOD`
280 ms, the harness virtual-key fifo, 294 taps in 70 s: 42 each of `prefs-open`,
`focus-next`, `activate`, `cancel`, plus the `tab tab` setup taps).

Both `[INFERENCE]` items from the plan hold: the outer headless sway accepted
`output HEADLESS-1 mode 1920x1080@120Hz` and `@144Hz` (`conditions.outer_outputs`
carries the applied mode). `GDK_DEBUG=renderer` printed nothing on this image, so the
GDK renderer per rung rests on `record.maps` only (`libgtk-4`, `libadwaita`, Mesa).

## Class: cost-bound

- Capture does not starve GTK: D1, L4 and D1-cpus8 drain the full feed.
- The CPU quota is not the limit: D1-cpus8 drains the full feed; under keyed input
  `QUAL_CPUS=8` leaves the main thread at 93.7 % and the drain at 95.4 lines/s.
- GTK is not paced by frame callbacks: 42.8 callbacks/s against 104.2 feeder ticks/s,
  with a full drain.
- The GTK renderer does not bound the drain: all four `GSK_RENDERER` values and both
  refresh rates drain the full feed.
- Keyed input alone collapses the drain: the GTK main thread goes from 18 % to
  94-95 % CPU and the drain from 208.3 to 89.7 lines/s. The candidate stays at
  19 % CPU and 208.3 lines/s under the same taps.

The cost sits in GTK handling of the keyed plan (preferences open, focus, activate,
cancel), not in the log or probe consumer: with idle input the consumer drains the
full feed on every rung.

## Branch: C (intrinsic)

- Not A. No lever from L1 to L4 changes anything because the feed is already whole
  without a lever; `QUAL_CPUS=8` under keyed input gives 95.4 lines/s, below the
  100 lines/s floor.
- Not B. The instrumented build of plan D5 separates the log and probe consumers.
  The rows above already show both consumers idle enough without keyed input, so no
  consumer file owns the bound.
- The L3 row is a separate unmeasured result (app exit under an outer pixman sway)
  and is not a lever candidate for A.

## Deviation from the planned rows

Plan D5 named an instrumented GTK build for the log and probe consumers. The D0 to
L4 rows left those consumers whole, so the driver added a keyed-input row instead
(`inject=1` in `probe.sh`). It reproduces the G15-hard collapse (76.7 to 100 lines/s
in the scored runs, 89.7 to 95.4 here without capture).

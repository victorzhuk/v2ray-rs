# Linux renderer qualification

## Requalification after the 2026-12-18 failure

This change measures first and fixes at the layer the trace names. The record of the
failed attempt is
[archived](../archive/2026-12-18-qualify-gpui-linux/qualification.md).

### Diagnosis

Tasks 1.2 to 1.5 are complete. Runs after task 1.5 used an isolated compositor only: nested
niri behind headless sway inside a container with no display socket, seat or input device
from the host. Tasks 1.2 and 1.4 ran on the live desktop session before that limit was set.
They are diagnostic evidence and do not enter the record.

#### Application trace (task 1.2)

One action cycle with `WAYLAND_DEBUG=1` on the candidate. The run was unmeasured
(`capture too slow`) because the debug output added cost. The gap from key press to the next
`wl_surface.commit` is below 10 ms for 8 of 9 keys. The median per action is 3.0 to 7.1 ms.
One Tab key took 15.8 ms. No key showed a lag of 40 ms or more. The gap from commit to the
next frame callback is about 14 ms on the two dialog opens and below 5 ms on the other
actions. The application commits a frame soon after each key. The main thread is not the
slow layer. One cycle is a small sample.

#### Injector (task 1.4)

| Injector | p50 | p95 |
| --- | ---: | ---: |
| `wtype`, one process per key | 31.5 ms | 64.5 ms |
| virtual keyboard over a FIFO | 55.3 ms | 60.3 ms |

The FIFO injector does not lower the median. The harness keeps `wtype`. The toggle action
sent four keys through two `wtype` processes and cost 64.5 ms of injector time. The harness
now scores single-key actions, so each action pays one process start.

#### Xvfb detector (task 1.5)

| Detector | False detections in the noise control | Sensitivity |
| --- | ---: | --- |
| Damage mask with the expand mask | 75 of 107 stamps | not reached |
| Frame crops with a rate floor | 0 of 107 stamps | 10 of 10 stamps |

The noise window is now 30 s on Xvfb, the same length as on the other rungs.

#### Workload ablation (task 1.3)

Candidate selftest on nested niri, six sensitivity stamps per leg, none lost.

| Workload feed | Capture interval p50 / p95 | Sensitivity p50 / p95 |
| --- | ---: | ---: |
| on, 208 lines per second | 20.4 ms / 23.2 ms | 53.4 ms / 77.0 ms |
| off | 7.6 ms / 9.2 ms | 21.0 ms / 76.4 ms |

The feed removes 32 ms at the median and leaves the 95th percentile unchanged. The workload
tick is one slow layer: `live.rs` calls `cx.notify()` for each of about 104 ticks per second,
and the software renderer of the nested compositor repaints for most of them. A second layer
sets the tail of about 76 ms and does not depend on the feed. The injector p95 of 64.5 ms
and software rendering are the known parts of that tail. This rung cannot separate them.

#### First valid measurement on the isolated compositor

Five scored runs per build on nested niri, none unmeasured. Candidate digest `c07d9e49`,
GTK digest `8a8a2ba1`.

| Build | Median of per-run p95 | Per-action p50 / p95 | Lost actions |
| --- | ---: | ---: | ---: |
| Candidate | 75.9 ms | 60.5 ms / 75.7 ms | 0 |
| GTK | 249.6 ms | 108.8 ms / 242.8 ms | 559 |

The candidate fails the 50 ms budget and passes the relative criterion: 3.3 times faster than
GTK with no lost action. The absolute budget cannot be shown on a software renderer without
GPU access. A hardware-accelerated rung needs the GPU render node inside the container.

#### Application change tried and withdrawn

One change was built and measured: the workload feed caused at most one notify per frame in
`live.rs` (candidate digest `090656f3`). Five scored runs per build on nested niri, none
unmeasured. Candidate median of per-run p95 `76.0 ms`, per-action p50 `60.5 ms`, p95
`76.0 ms`, lost actions `0`. Every candidate number is within 0.3 ms of the measurement
before the change. The change has no measured effect and was withdrawn. The application
source is unchanged in this change.

#### Decision

The application gets no change. The trace shows no slow main thread, and the notify rate
does not move the result. With the feed off there is no workload repaint at all. With one
notify per frame the software renderer still repaints at the frame rate and stays
saturated. On this rung the latency is software rendering plus the injector. The harness
changes are in commit `fa60219`.

The nested niri rung supports the relative criterion only. The 50 ms budget needs a
hardware-accelerated rung, which needs the GPU render node inside the container. Until
that rung exists, the absolute budget is unverified.

#### Harness selftests on isolated displays

One selftest per rung inside the container, after the harness changes in commit `fa60219`.

| Rung | Build | Status | Stamps measured / lost | Sensitivity p50 / p95 | False detections |
| --- | --- | --- | --- | ---: | ---: | ---: |
| sway, headless | Candidate | pass | 6 / 0 | 32.3 ms / 45.0 ms | 0 |
| sway, headless | GTK | pass | 6 / 0 | 221.6 ms / 685.7 ms | 0 |
| Xvfb | Candidate | pass | 10 / 0 | 24.4 ms / 34.7 ms | 0 |
| Xvfb | GTK | pass | 10 / 0 | 139.7 ms / 296.2 ms | 0 |
| niri, nested | Candidate | pass | 6 / 0 | see the ablation table | 0 |
| niri, nested | GTK | pass | 6 / 0 | 254.9 ms / 464.5 ms | 0 |

The Xvfb noise window is 30 s. The sway and Xvfb selftests ran on candidate digest
`090656f3`, which holds the withdrawn application change. The niri scored runs before and
after that change agree within 0.3 ms. These selftests show that the harness is valid on
each rung. They are not a scored measurement of sway or Xvfb.

### Disposition

Pending. Publication of the GPUI release stays blocked until this change passes.

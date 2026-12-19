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

#### Final matrix

Every gate ran inside the container, on nested niri, nested sway, Xwayland-satellite or
Xvfb. No gate used the live desktop session. The only device passed to a container is
`/dev/dri/renderD128`. Revision `95c661a939ab`, candidate digest `c07d9e49`, GTK digest
`8a8a2ba1`. `summary.json` reports `certified: false`.

#### G15 latency detail

Source: `results.json` and `verdict.json` of each invocation under
[`evidence/95c661a939ab-c07d9e493c2f/latency`](trial/fullapp/evidence/95c661a939ab-c07d9e493c2f/latency).
Latencies are the median of the per-run p95 in ms. The injector-excluded figure is a lower
bound of the application latency. The pre-injection figure is the upper bound.

| Rung | Invocation | Candidate excluded p95 | Candidate pre-injection p95 | Injector p95 | Candidate lost | GTK excluded p95 | GTK lost | Verdict |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Xvfb | `invocation.E8LtRHMN` | 30.0 | 34.1 | 4.3 | 0 | 172.9 | 257 | recorded |
| sway | `invocation.W4BuUCD4` | 16.2 | 50.1 | 56.5 | 0 | 143.9 | 299 | recorded |
| Xwayland | `invocation.knsfqhaC` | 33.6 | 36.9 | 3.8 | 0 | 171.8 | 238 | pass |
| Xwayland | `invocation.RZ0YjUYo` | 33.3 | 36.7 | 3.7 | 0 | 191.9 | 252 | pass |
| Xwayland | `invocation.HD1tRMjh` | 35.5 | 38.8 | 4.1 | 0 | 189.9 | 261 | pass |
| niri | `invocation.XVlJXrIJ` | none | none | none | none | none | none | unmeasured: candidate selftest below 200 lines per second |
| niri | `invocation.mH4oNHvb` | 45.0 | 77.8 | 56.1 | 0 | 219.2, 4 runs | 411 | unmeasured: GTK at 89.0 lines per second |
| niri | `invocation.P0HBBnw7` | 45.9 | 78.0 | 56.1 | 0 | 185.4, 1 run | 138 | unmeasured: GTK at 76.7 to 83.3 lines per second |

Xwayland is within the 50 ms budget in all three invocations. On niri the candidate is
within the budget in both measured invocations, with zero lost actions. The niri rung has
no verdict: the GTK build does not reach its 100 lines per second feeder floor on the
hardware rung, so the relative criterion cannot be scored.

#### Other gates

Source: [`records.tsv`](trial/fullapp/evidence/95c661a939ab-c07d9e493c2f/records.tsv).

| Gate | Status | Reason |
| --- | --- | --- |
| G1 | pass | display-gates.sh G1 (gpu=1) |
| G2 | pass | display-gates.sh G2 (gpu=1) |
| G3 | pass | display-gates.sh G3 (gpu=0) |
| G4 | pass | display-gates.sh G4 (gpu=0) |
| G5 | pass | display-gates.sh G5 (gpu=0) |
| G6 | pass | xvfb, xwayland, niri, sway pass |
| G7 | pass | xvfb, xwayland, niri, sway pass |
| G8 | pass | xvfb, xwayland, niri, sway pass |
| G9 | pass | xvfb, xwayland, niri, sway pass |
| G10 | pass | xvfb, xwayland, niri, sway pass |
| G11 | pass | xvfb, xwayland, niri, sway pass |
| G12 | pass | xvfb, xwayland, niri, sway pass |
| G13 | pass | lifecycle.sh suspend |
| G14 | pass | lifecycle.sh sigterm |
| G15 soft | pass | latency.sh soft |
| G15 hard | unmeasured | latency.sh hard: niri rung, see the table above |
| G16 | pass | perf.sh |
| G17 | pass | deps.sh |
| G18 | pass | compiler.sh: check, test, clippy and musl binaries pass on 1.100.0. CI run `50447627174` passes on `ef024e29b5` after the push. |

#### Deviations

- Replacements: the hard leg ran three times. `invocation.mH4oNHvb` and
  `invocation.P0HBBnw7` are the two allowed replacements of the niri rung. The Xwayland
  rung ran again in each replacement (`invocation.RZ0YjUYo`, `invocation.HD1tRMjh`).
- Ported gates: the nine gates that used the live session now run on nested servers in
  the container. G1 switches the scale of one nested output instead of moving the window
  between two host outputs.
- Harness fixes during the port: `lib.sh` skips a stale socket entry
  (`7b8de694c5`); the expand click hits the chevron and Xvfb frames no longer hold the
  pointer (`95c661a939`); the gate filter keeps the leg suffix lowercase.
- Capture: nested niri is captured from the outer sway (`44df228a56`).
- GTK feeder floors decide the rung verdict: 100 lines per second on the hard rung
  leaves niri unmeasured. `baseline_saturated` is null in every verdict.
- GPU: hardware rungs use `/dev/dri/renderD128` only.
- The trace and injector runs of tasks 1.2 and 1.4 ran on the live session and are
  diagnostic only.
- `run-all.sh` ran from the repo copy, because it reads the revision with git.
- Commit `1c4e11df12` holds the analyzer clock, the design record and part of the
  harness change that `7f1503e366` completes.
- CI ran on `ef024e29b5`, not on the matrix revision. The difference is files under
  `openspec/` only; `compiler/ci-status.json` holds the run result.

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

**FAIL (Hold).** G15-hard=unmeasured. Publication of the GPUI release stays blocked.

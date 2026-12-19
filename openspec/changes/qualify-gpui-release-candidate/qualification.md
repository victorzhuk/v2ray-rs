# Linux renderer qualification

## Release candidate qualification

This change diagnoses the GTK feed drain on the nested niri rung, gates publication on a
qualification report, and qualifies one CI-built candidate on one revision. Earlier records:
[requalification](../archive/2026-12-19-requalify-gpui-linux-latency/qualification.md) and
[first attempt](../archive/2026-12-18-qualify-gpui-linux/qualification.md).

### Current state

Revision `63feb699a24e`. The last matrix attempt `95c661a939ab` on candidate `c07d9e493c2f`
passed G1 to G14, G15-soft, G16 and G17. G15-hard is unmeasured: the candidate is within the
50 ms budget at 45.0 and 45.9 ms p95 with zero lost actions, and the GTK keyed baseline
drains 76.7 to 100 lines per second on nested niri, below its 100 lines per second floor.
`summary.json` reports `certified: false` with `filter` `G18`.

The owner chose C1. The predeclared saturation threshold is a mean GTK main-thread CPU
share of at least 90 % of one CPU over the measure window, declared before the scored run.

### Diagnosis

[Findings](trial/gtk-drain/findings.md), 2026-12-19, unscored. Class: cost-bound. Branch: C.

With idle input the GTK keyed baseline `8a8a2ba1` drains the full feed (208.3 lines/s,
104.2 updates/s) on every rung: no capture, harness capture, `QUAL_CPUS=8`, outer output
at 120 Hz and 144 Hz, the four `GSK_RENDERER` values, capture at 20 fps. Main thread CPU
stays at 16 to 36 %. Frame callbacks run at 43/s against 104 feeder ticks/s, so GTK is
not paced by them.

Keyed input alone collapses the drain. The measure-phase plan (4.2 taps/s) puts the GTK
main thread at 94 to 95 % CPU and the drain at 89.7 lines/s and 44.8 updates/s without
capture, 138.0 and 69.0 with capture, 95.4 and 47.7 under `QUAL_CPUS=8`. The candidate
stays at 19 % CPU and 208.3 lines/s under the same taps.

No lever qualifies for branch A and no consumer file owns the bound, so the rule selects
branch C. The owner chose C1 on 2026-12-19. The harness applies the rule before the final revision.

### Release candidate qualification

Pending. This section records the final revision, candidate SHA-256, GTK digest, CI run id,
final matrix table, G15 detail, other gates, deviations and disposition.

### Disposition

**HOLD.** Publication of the GPUI release stays blocked until the matrix certifies one
CI-built candidate.

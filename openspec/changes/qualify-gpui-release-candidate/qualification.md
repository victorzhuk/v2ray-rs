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

### Diagnosis

Pending. The unscored probe matrix, the class and the branch decision are recorded here.

### Release candidate qualification

Pending. This section records the final revision, candidate SHA-256, GTK digest, CI run id,
final matrix table, G15 detail, other gates, deviations and disposition.

### Disposition

**HOLD.** Publication of the GPUI release stays blocked until the matrix certifies one
CI-built candidate.

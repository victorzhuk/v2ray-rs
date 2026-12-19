# Proposal

## Why

The last full application requalification passed every gate except G15-hard on nested niri.
The candidate measures 45.0 and 45.9 ms p95 with zero lost actions. The GTK keyed baseline
drains 76.7 to 100 lines per second on that rung, below its 100 lines per second workload
floor, so every GTK run is unmeasured and the relative criterion cannot be scored. The
qualification record is also not bound to a revision, candidate digest and CI build by a
publication gate.

## What Changes

- Diagnose the GTK feed drain on nested niri with unscored probe runs. Classify the cause and
  select one branch: a harness lever, a GTK source fix or a stop.
- Apply the selected branch, then take the candidate from CI at one revision.
- Add a qualification report checker and a release workflow job that rejects a missing,
  failed, partial or mismatched report before publication.
- Repeat G1 through G18 on the CI-built candidate with 5 scored runs per build on each
  hardware backend. Check the optional GTK source build.
- Write `docs/qualification/v0.23.0.json` with the revision, candidate SHA-256, every gate
  status and the CI run that built the candidate. Rehearse a release dispatch before the
  owner pushes the tag.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `linux-renderer-compatibility`: a certified matrix record names the tested revision, the
  candidate SHA-256, every gate status and the CI run that built the candidate.

## Impact

- Code: none by default. A GTK source fix changes one consumer path only when the diagnosis
  selects it.
- Harness: `trial/fullapp/` in this change, copied from the archived change
  `2026-12-19-requalify-gpui-linux-latency`, adds `QUAL_CPUS`, `QUAL_BUILDS` and `QUAL_RUNS`
  diagnostic knobs. No scored-run default changes. The archive is not edited.
- Release: `scripts/check-qualification.py`, `scripts/test-qualification.sh`, `Makefile`,
  `.github/workflows/release.yml` and `docs/RELEASE.md`. No new dependencies.
- Publication of the GPUI release stays blocked until this change passes.

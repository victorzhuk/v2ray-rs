# Tasks

Ordered: diagnose, gate, qualify, record. Scored runs are capped at 5 per build on each
hardware backend. Times assume the candidate and GTK binaries already build.
Complete tasks 5.1 and 5.2 and declare the task 5.3 criterion before task 3.1.

## 1. Diagnose the GTK feed drain

- [x] 1.1 Create the probe scripts in `trial/gtk-drain/`: host runner, container probe, per-thread CPU sampler, capture load and summary. (25 min)
- [x] 1.2 Run D0 to L4 inside the container, with the candidate on nested niri as the positive control. Write one JSON per run. (90 min) D5 runs an instrumented GTK build from a disposable checkout only when D0 to L4 are inconclusive. Result: 17 planned rows, one (L3) unmeasured because the app exited. A keyed-input row replaced the instrumented build and reproduced the collapse.
- [x] 1.3 Classify the drain in `trial/gtk-drain/findings.md` and select one branch of the design rule. (25 min) Result: cost-bound, branch C.
- [x] 1.4 Apply the selected branch. Branch A: apply the selected lever to `trial/fullapp/` and record it as a deviation. Branch B: fix the named consumer, rebuild the keyed baseline and rerun the nested niri GTK row. Branch C: stop and present the evidence to the owner. (60 min) Result: branch C, evidence presented, wait for the owner.

## 2. Gate publication

- [x] 2.1 Add `scripts/check-qualification.py` and `scripts/test-qualification.sh` with the missing, failed, partial and mismatched report cases. Add the `test-qualification` Makefile target. (30 min)
- [x] 2.2 Add the `qualification` job to `.github/workflows/release.yml` and make `release` need it. Record the report path, the bound fields and the two excluded directories in `docs/RELEASE.md`. (30 min)
- [x] 2.3 Rehearse the missing report: two dispatches at the gated revision fail the `qualification` job and skip `release` and `aur`. Record both run ids and the tarball digests. (25 min) Result: runs `50484787321` and `50484769372` at `d007930146dd`, both with `qualification` failed, `release` and `aur` skipped. Tarballs `af5000ba9897` and `a9d21dadb45e`; the `bin/v2ray-rs` inside both is `3171d3b1728a`, so the executable is reproducible.

## 3. Qualify the release candidate

- [ ] 3.1 Build the candidate from CI at the final revision and record its SHA-256. (25 min)
- [ ] 3.2 Repeat G1 through G18 on the CI-built candidate. Require `certified: true`, `filter` `ALL`, 19 gate rows and 5 scored runs per build on each hardware backend. (about 2 h 25 min)
- [ ] 3.3 Verify the optional GTK source build: GTK-only and combined linkage, build graph and launch checks with positive and negative controls. Record CI evidence at the final revision. (about 1 h)
- [ ] 3.4 Rehearse the release workflow at the recorded revision with the qualification report present. Every job passes and `release` and `aur` stay skipped on the branch. (25 min)

## 4. Record

- [ ] 4.1 Write `docs/qualification/v0.23.0.json` and complete `qualification.md` with the diagnosis link, revision, digests, CI run id, final matrix, G15 detail, other gates, deviations and disposition. (30 min)
- [ ] 4.2 Check the switch and retain tasks with result notes and record deviations. (20 min)
- [ ] 4.3 `openspec validate qualify-gpui-release-candidate --type change --strict --no-interactive`. Commit the record and push. (15 min)

## 5. Apply owner decision C1

- [ ] 5.1 Apply the saturated baseline rule in the latency harness. Keep the candidate budgets unchanged.
- [ ] 5.2 Declare the rule and predeclare the 90 % main-thread CPU threshold in the spec and design.
- [ ] 5.3 Record `baseline_saturated: true` for niri in the `G15-hard` leg of the final matrix. Require mean main-thread CPU of at least 90 % and gate `pass`.

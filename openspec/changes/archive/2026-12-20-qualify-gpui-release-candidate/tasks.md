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

- [x] 3.1 Build the candidate from CI at the final revision and record its SHA-256. (25 min) Result: Release run `50492190333` at `ade812a8aaba810e5bca12d3e614e1af57dc595f` (identical outside `openspec/` to `928b56e27940`), tarball `959df3ffdb0fd9ed9051945258429f8db71e0e82aeffb9a34b65a7e9ca1eeac0`, candidate `bin/v2ray-rs` `3171d3b1728ac03e20b00320bdd18d569c355d5293026115c84d7e82c2508512`.
- [x] 3.2 Repeat G1 through G18 on the CI-built candidate. Require `certified: true`, `filter` `ALL`, 19 gate rows and 5 scored runs per build on each hardware backend. (about 2 h 25 min) Result: 19/19 pass at `928b56e27940` (`certified: true`, `discarded_stale_rows: 0`, 5 runs/build on `xwayland` and `niri`). Dec 20 `ALL` run passed 18/19; single owner-approved `G12` replacement passed 4/4 backends. `docs/qualification/v0.23.0.json` reconciles `filter` to `"ALL"`.
- [x] 3.3 Verify the optional GTK source build: GTK-only and combined linkage, build graph and launch checks with positive and negative controls. Record CI evidence at the final revision. (about 1 h) Result: `trial/gtk-build/evidence/` (`launch-check.json` 4/4 pass, `linkage.txt`, `cargo-tree-normal.txt`) and CI run `50493987646` at `928b56e27940`.
- [x] 3.4 Rehearse the release workflow at the recorded revision with the qualification report present. Every job passes and `release` and `aur` stay skipped on the branch. (25 min) Result: Release run `50621131814` at `d7e1cb1214a542675f9b22b98a40107fdef6f82e` passed all 12 quality/build/qualification/smoke/Arch jobs; `Publish release` and `Publish to AUR` stayed skipped.

## 4. Record

- [x] 4.1 Write `docs/qualification/v0.23.0.json` and complete `qualification.md` with the diagnosis link, revision, digests, CI run id, final matrix, G15 detail, other gates, deviations and disposition. (30 min) Result: `make test-qualification` 7/7 ok and `scripts/check-qualification.py` accepted `928b56e27940` / `3171d3b1728a`.
- [x] 4.2 Check the switch and retain tasks with result notes and record deviations. (20 min) Result: updated `switch-linux-releases-to-gpui/tasks.md` (`2.2`, `3.1`) and `retain-gtk-linux-source-build/tasks.md` (`1.1`, `1.2`).
- [x] 4.3 `openspec validate qualify-gpui-release-candidate --type change --strict --no-interactive`. Commit the record and push. (15 min) Result: validation passed; committed and pushed as `d7e1cb1214a542675f9b22b98a40107fdef6f82e`.

## 5. Apply owner decision C1

- [x] 5.1 Apply the saturated baseline rule in the latency harness. Keep the candidate budgets unchanged. Result: commit `04a52b2`.
- [x] 5.2 Declare the rule and predeclare the 90 % main-thread CPU threshold in the spec and design. Result: commit `ade812a`.
- [x] 5.3 Record `baseline_saturated: true` for niri in the `G15-hard` leg of the final matrix. Require mean main-thread CPU of at least 90 % and gate `pass`. Result: satisfied with stronger direct pass — on `niri` (`invocation.4I6wm57S`), all 5 GTK runs met the 100/50 feed floors (4 at 208.2-208.5 lines/s and 76.8-79.0% CPU; run 4 at 106.59 lines/s and 94.95% CPU), so `baseline_saturated: false`, `relative: pass`, and `gate: pass`. C1 rule remains intact in spec and harness.

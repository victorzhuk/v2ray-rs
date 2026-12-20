# Linux renderer qualification

## Release candidate qualification

This change diagnoses the GTK feed drain on the nested niri rung, gates publication on a
qualification report, and qualifies one CI-built candidate on one revision. Earlier records:
[requalification](../2026-12-19-requalify-gpui-linux-latency/qualification.md) and
[first attempt](../2026-12-18-qualify-gpui-linux/qualification.md).

### Current state

Revision `928b56e27940dffdf6f93a953529fc46e8897703`. Candidate
`3171d3b1728ac03e20b00320bdd18d569c355d5293026115c84d7e82c2508512` passed all 19 gates
(`G1` to `G18`, including both `G15` legs). [`docs/qualification/v0.23.0.json`](../../../../docs/qualification/v0.23.0.json)
reports `certified: true` with `filter: "ALL"`, accepted by `scripts/check-qualification.py`.

The owner chose C1 on 2026-12-19 with a predeclared 90 % main-thread CPU threshold. On the
final `G15-hard` `niri` run, all five GTK baseline runs met the 100 lines/s and 50 updates/s
floors, so C1 saturation did not trigger and `niri` passed directly on both absolute and
relative budgets.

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
branch C. The owner chose C1 on 2026-12-19. The harness keeps C1 enabled.

### Release candidate qualification

- Revision: `928b56e27940dffdf6f93a953529fc46e8897703`
- Candidate SHA-256: `3171d3b1728ac03e20b00320bdd18d569c355d5293026115c84d7e82c2508512`
- GTK keyed baseline SHA-256: `8a8a2ba190d92ea84eb017d64ee149e3c1dbed71db1ca1c925e2a472e44187ec`
- GTK `0.22.1` SHA-256 (`G7`): `3cc77a6e76b2b29ee546d953059105df9a00f8f53fd7629828ba20c1a4d772c0`
- GTK-only source build SHA-256: `232be7b44ff14653a1443039fcb8bcee6c446177f3c1cbde9b4fe99102baf769`
- Combined source build SHA-256: `1dae83bfb35667ad29f901677e9c87cce9e5eeba1f71701a1368d85c0cb6a8e1`
- CI build (Release): run `50492190333` on `ade812a8aaba810e5bca12d3e614e1af57dc595f`, tarball SHA-256 `959df3ffdb0fd9ed9051945258429f8db71e0e82aeffb9a34b65a7e9ca1eeac0`
- CI quality: run `50493987646` on `928b56e27940dffdf6f93a953529fc46e8897703` (Format, Clippy, Test, Isolated routing acceptance, Advisory audit: all success)
- Release workflow rehearsal: run `50621131814` on `master` at `d7e1cb1214a542675f9b22b98a40107fdef6f82e` (all 12 build, quality, qualification, smoke, and Arch package jobs passed; `Publish release` and `Publish to AUR` skipped)

#### Final matrix

Every gate ran inside isolated containers (`QUAL_WITH_WAYLAND=0`, only `/dev/dri/renderD128`
passed to GPU gates) or on the host (`G17`, `G18`). Source:
[`records.tsv`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/records.tsv).

| Gate | Status | Reason |
| --- | --- | --- |
| G1 | pass | display-gates.sh G1 (gpu=1) |
| G2 | pass | display-gates.sh G2 (gpu=1) |
| G3 | pass | display-gates.sh G3 (gpu=0) |
| G4 | pass | display-gates.sh G4 (gpu=0) |
| G5 | pass | display-gates.sh G5 (gpu=0) |
| G6 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G7 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G8 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G9 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G10 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G11 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass |
| G12 | pass | backends: xvfb=pass xwayland=pass niri=pass sway=pass (approved replacement after attempt 1 failed once on xwayland `before-tray`) |
| G13 | pass | lifecycle.sh suspend |
| G14 | pass | lifecycle.sh sigterm |
| G15 soft | pass | latency.sh soft (`xvfb` and `sway` recorded, budget pass) |
| G15 hard | pass | latency.sh hard (`xwayland` and `niri` pass, `baseline_saturated: false`) |
| G16 | pass | perf.sh |
| G17 | pass | host bash deps.sh, outputs `$SCRATCH/out/attempts/928b56e27940-3171d3b1728a/deps` |
| G18 | pass | host bash compiler.sh, outputs `$SCRATCH/out/attempts/928b56e27940-3171d3b1728a/compiler` |

#### G15 latency detail

Source: `results.json` and `verdict.json` under
[`evidence/928b56e27940-3171d3b1728a/latency`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/latency).
Five scored runs per build on every rung. Latencies are medians of per-run p95 in ms.

| Rung | Invocation | Cand excl p95 | Cand pre-inj p95 | Injector p95 | Cand lost | GTK excl p95 | GTK pre-inj p95 | GTK lost | Saturated | Relative | Verdict |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- | --- |
| xvfb | `invocation.W4aZgiJs` | 32.22 | 35.45 | 3.96 | 0 | 188.81 | 192.31 | 241 | false | pass | recorded |
| sway | `invocation.SoxLfDJk` | 16.63 | 50.37 | 56.40 | 0 | 166.18 | 198.63 | 498 | false | pass | recorded |
| xwayland | `invocation.vgLFRP0M` | 34.37 | 37.68 | 4.01 | 0 | 266.83 | 270.10 | 193 | false | pass | pass |
| niri | `invocation.4I6wm57S` | 45.43 | 77.87 | 55.82 | 0 | 127.30 | 158.86 | 157 | false | pass | pass |

On `niri`, all five GTK runs stayed above the 100 lines/s and 50 updates/s feed floors
(runs 1, 2, 3, and 5 drained 208.2 to 208.5 lines/s at 76.81 to 79.00 % main CPU; run 4
drained 106.59 lines/s and 53.29 updates/s at 94.95 % main CPU). C1 saturation did not
trigger; `niri` passed directly on both the absolute (`45.43 <= 50` ms, zero lost) and
relative (`45.43 <= 0.8 * 127.30 = 101.84` ms) criteria.

#### Other gates (G16, G17, G18)

- **G16** ([`perf/results.json`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/perf/results.json)):
  startup median `501 ms` vs GTK `5066 ms`; RSS after 60 s `241192 kB` vs `1271056 kB`;
  window-open idle `0.00 %` vs `2.18 %`; tray-only idle `0.00 %` vs `0.00 %`;
  binary size `66650400` bytes vs `22097072` bytes.
- **G17** ([`deps/summary.json`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/deps/summary.json)):
  `918` crates, `39` direct, `909` registry, `9` workspace members, `246` renamed edges,
  `99` duplicate version groups, `9` missing license, `0` non-registry sources.
  `cargo audit --file Cargo.lock` scanned `951` dependencies with `0` vulnerabilities and
  `14` allowed warnings. Two clean release builds exited `0` on `--help`
  (`75513839b84c0e0ed5a45aedcec335a85514efe1893d078a4e9f0645d969a032`,
  `308480d9baadd7dc562a22f568de7da0851c407ae35fcef20cd7fc9bee7de0d0`).
- **G18** ([`compiler/summary.json`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/compiler/summary.json)):
  toolchain `1.100.0`, `x86_64-unknown-linux-musl`; `check`, `test`, `clippy`, and `musl`
  all exited `0`. Static helper digests: `v2ray-rs-netctl` `961237ea96af...`,
  `v2ray-rs-run` `32b9980d450b...`, `v2ray-rs-antidpi` `c966fc82f9d9...`.
  CI run `50493987646` succeeded at `928b56e27940dffdf6f93a953529fc46e8897703`.

#### Optional GTK source-build check

Evidence under [`trial/gtk-build/evidence/`](trial/gtk-build/evidence/):

- [`launch-check.json`](trial/gtk-build/evidence/launch-check.json): 4/4 rows passed on Xvfb
  with `window_found: true`, `processes: 1`, `exit_status: 0` (`exit_s` <= `1.408 s`):
  - `gtk-only` (`232be7b44ff1`): `gtk_mapped: true`
  - `combined` (`1dae83bfb356`): `gtk_mapped: false`
  - `gtk-keyed` (`8a8a2ba190d9`): `gtk_mapped: true`
  - `candidate` (`3171d3b1728a`): `gtk_mapped: false`
- [`linkage.txt`](trial/gtk-build/evidence/linkage.txt): `readelf -d` confirms `gtk-only`
  and `gtk-keyed` link `libadwaita-1.so.0` and `libgtk-4.so.1`, while `combined` and
  `candidate` link `libxcb.so.1`, `libxkbcommon.so.0`, and `libxkbcommon-x11.so.0` only.
- [`cargo-tree-normal.txt`](trial/gtk-build/evidence/cargo-tree-normal.txt):
  `--no-default-features --features gtk-ui,geodata-fetch` resolves `relm4`/`gtk4`/`libadwaita`
  without `gpui-kit`; default resolves `gpui-kit` without GTK; `--all-features` resolves both.
- CI run `50493987646` passed all-features Clippy, UI feature matrix, and optional GTK tests.

#### Deviations

1. **Dec 19 interrupted matrix replacement (owner approved):** On 2026-12-19, an earlier
   attempt on `928b56e27940` hit a `199.82 lines/s` dip on the `sway` selftest
   (`invocation.udbMfNAX`, 0 scored runs) and aborted mid-`run-2` on `xwayland`
   (`invocation.H6gP0KSu`, 1 candidate scored run; `niri` never started). The owner approved
   replacing it with the full Dec 20 `run-all.sh ALL` run.
2. **Dec 20 `G12` replacement (owner approved):** During the Dec 20 `ALL` run,
   `G12-xwayland` failed once on the first `before-tray` hide check (`count=1 alive=yes`);
   the app log shows `on_window_should_close` did not fire for that first `WM_DELETE_WINDOW`
   message, while all 14 subsequent close/restore checks passed, `xvfb`/`niri`/`sway` passed,
   and `G12-xwayland` passed on Dec 19 on the same binary. Failed logs are preserved as
   [`G12-failed-attempt1.log.txt`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/G12-failed-attempt1.log.txt)
   and
   [`G12-xwayland-failed-attempt1.log.txt`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/G12-xwayland-failed-attempt1.log.txt).
   The owner approved one `GATE=G12` replacement run, which passed all four backends.
3. **`filter: "ALL"` reconciliation:** `GATE=G12 ./run-all.sh` wrote `filter: "G12"` into
   the raw summary (preserved as
   [`summary-raw-g12.json`](trial/fullapp/evidence/928b56e27940-3171d3b1728a/summary-raw-g12.json)).
   `docs/qualification/v0.23.0.json` reconciles `filter` to `"ALL"` because all 19 rows
   came from the Dec 20 `ALL` run plus the single owner-approved `G12` replacement on the
   same revision and digest.
4. **CI build revision:** Release run `50492190333` built candidate `3171d3b1728a` at
   `ade812a8aaba810e5bca12d3e614e1af57dc595f`. Revision `928b56e27940dffdf6f93a953529fc46e8897703`
   differs only by adding `openspec/changes/qualify-gpui-release-candidate/trial/gtk-build/launch-check.sh`.
5. **Path redaction:** Local workspace and scratch paths in `docs/qualification/v0.23.0.json`
   and committed evidence files are redacted to `$SCRATCH`, `$REPO`, and `$HOME`.

### Disposition

**PASS (Certified).** All 19 gates pass for revision `928b56e27940dffdf6f93a953529fc46e8897703`
and candidate `3171d3b1728ac03e20b00320bdd18d569c355d5293026115c84d7e82c2508512`. Ready for
Release branch rehearsal and owner `v0.23.0` tag push.

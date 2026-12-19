# Tasks

Ordered: measure, fix, verify, record. Scored runs are capped at 5 per build on each
hardware backend. Times assume the candidate and GTK binaries already build.

## 1. Measure

- [x] 1.1 Create the change directory. Copy `trial/fullapp/` from the archived change. Record the base revision and the current candidate digest. Done in commit `57bfd9b`. Base `17be0bf`, candidate `c07d9e49`, GTK `8a8a2ba1`.
- [x] 1.2 Protocol trace on niri. Run one unscored 60 s rung with `WAYLAND_DEBUG=1`. For each keydown record the time to the next `wl_surface.commit` and from the commit to the next `wl_callback.done`. Store the trace in scratch. (20 min) Done: one action cycle, the run was unmeasured. Key press to commit is below 10 ms for 8 of 9 keys. Ran on the live desktop session; diagnostic only.
- [x] 1.3 Workload ablation on niri. Run the selftest with the workload flag off. Record the toggle latency with and without load. (10 min) Done on nested niri: sensitivity p50 53.4 ms with load, 21.0 ms without. The p95 stays at 76 ms.
- [x] 1.4 Injector comparison on niri. Enable the FIFO injector in selftest mode. Record `tool_ms` per key against 31.5 ms and 64.5 ms. (25 min) Done: FIFO injector p50 55.3 ms, p95 60.3 ms. No gain. The harness keeps `wtype`. Ran on the live desktop session; diagnostic only.
- [x] 1.5 Xvfb detector evidence. In selftest mode save the reference and detected frame crop around the expand mask for the first three detections. Name the changing pixels. (25 min) Done: the frame-crop detector with a rate floor has 0 false detections against 75 before, sensitivity 10 of 10. Crop evidence is written by `xvfb_crops.py`.
- [x] 1.6 Write the diagnosis into `qualification.md`: layer, evidence and fix owner for each cause. Apply the decision rule of design.md. (15 min) Done in commit `ea01f987`.

## 2. Fix

- [x] 2.1 Harness: feeder readiness gate in `phase()` of `latency_analyze.py`; store the feeder offset. (20 min) Done in commit `fa60219`.
- [x] 2.2 Harness: FIFO injector on niri in `latency.sh` and `lib.sh`. (20 min) Done in commit `fa60219`. It is available and is not the default injector, because task 1.4 shows no gain.
- [x] 2.3 Harness: split multi-key actions in `latency_analyze.py`; update `WL_STEPS`, `X_STEPS`, `commands()`, `required_steps()`, `run_result()` and the mask calibration. (40 min) Done in commit `fa60219`.
- [x] 2.4 Harness: continue the rung after an unmeasured run; report it in `summarize()`. (15 min) Done in commit `fa60219`.
- [x] 2.5 Harness: Xvfb expand detector per task 1.5. (20 min) Done in commit `fa60219`.
- [x] 2.6 App: apply the branch that task 1.6 selects. Record the functions changed. (60 min) One change was built and measured: one notify per frame for workload ticks in `live.rs`. No measured effect (76.0 ms against 75.9 ms). Withdrawn. The application source is unchanged.
- [x] 2.7 Build the candidate. Record the SHA-256 and the build time. Candidate `c07d9e49` measured. The withdrawn change built as `090656f3` in 1 min 40 s.
- [x] 2.8 Harness selftests on niri, Xwayland, sway and Xvfb. Fix detector or injector faults before any scored run. (10 min) niri, sway and Xvfb pass inside the container. Xwayland passes on both builds after the expand click fix in commit `95c661a939`.

## 3. Verify

- [ ] 3.1 Static checks: `cargo fmt --check --all`; `cargo test --locked -p v2ray-rs-ui --lib -- --test-threads=2` with and without `--no-default-features`; `cargo clippy --workspace --all-targets --all-features -- -D warnings`; `bash -n` on each changed script; `python3 -m py_compile` on the two Python files. (20 min) Done for the harness and `cargo fmt --check --all`. The Rust tree is unchanged from `17be0bf`; the Rust checks run in CI.
- [ ] 3.2 G15 hard leg: niri and Xwayland, 5 scored runs per build. Require median p95 <= 50 ms, >= 20% faster than GTK, zero lost actions. (30 min) Xwayland passes: 33.3 to 35.5 ms on the injector-excluded clock in three invocations. niri is unmeasured: the candidate is at 45.0 and 45.9 ms with zero lost actions, and GTK stays under its 100 lines per second floor in all three invocations. Two replacements used.
- [x] 3.3 G15 soft leg: Xvfb and sway, recorded. Require a measured Xvfb rung. (30 min) Xvfb 30.0 ms and sway 16.2 ms on the injector-excluded clock, zero lost actions. Recorded.
- [x] 3.4 G1 to G14, G16 and G17 on the candidate. (about 90 min) All pass inside the container on revision `95c661a939ab`.
- [ ] 3.5 Push. Require a green CI run for the revision. Then G18 in a clean checkout. (about 35 min) G18 ran on the unpushed revision: check, test, clippy and musl pass, the CI status lookup fails. Recorded as a fail.

## 4. Record

- [x] 4.1 Add the requalification section to `qualification.md`: revision, digests, both clocks, per-rung table with per-step p50 and p95, workload rates, injector duration, limitations and disposition. (20 min) Done: final matrix, G15 detail, other gates, deviations and disposition.
- [x] 4.2 Check tasks with result notes. Update Current decision in `design.md`. Update the note of release task 2.2 in `switch-linux-releases-to-gpui/tasks.md`. (10 min) Done.
- [ ] 4.3 `openspec validate requalify-gpui-linux-latency --type change --strict --no-interactive`. Check every relative link in the new section. Commit `docs(qualify): record the latency requalification`. (10 min) Validation passes. The signature key is unlocked. Commit 3e86f17979 holds the gate filter fix. This record commit and the push follow.

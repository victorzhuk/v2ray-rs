# Tasks

Ordered: measure, fix, verify, record. Scored runs are capped at 5 per build on each
hardware backend. Times assume the candidate and GTK binaries already build.

## 1. Measure

- [ ] 1.1 Create the change directory. Copy `trial/fullapp/` from the archived change. Record the base revision and the current candidate digest.
- [ ] 1.2 Protocol trace on niri. Run one unscored 60 s rung with `WAYLAND_DEBUG=1`. For each keydown record the time to the next `wl_surface.commit` and from the commit to the next `wl_callback.done`. Store the trace in scratch. (20 min)
- [ ] 1.3 Workload ablation on niri. Run the selftest with the workload flag off. Record the toggle latency with and without load. (10 min)
- [ ] 1.4 Injector comparison on niri. Enable the FIFO injector in selftest mode. Record `tool_ms` per key against 31.5 ms and 64.5 ms. (25 min)
- [ ] 1.5 Xvfb detector evidence. In selftest mode save the reference and detected frame crop around the expand mask for the first three detections. Name the changing pixels. (25 min)
- [ ] 1.6 Write the diagnosis into `qualification.md`: layer, evidence and fix owner for each cause. Apply the decision rule of design.md. (15 min)

## 2. Fix

- [ ] 2.1 Harness: feeder readiness gate in `phase()` of `latency_analyze.py`; store the feeder offset. (20 min)
- [ ] 2.2 Harness: FIFO injector on niri in `latency.sh` and `lib.sh`. (20 min)
- [ ] 2.3 Harness: split multi-key actions in `latency_analyze.py`; update `WL_STEPS`, `X_STEPS`, `commands()`, `required_steps()`, `run_result()` and the mask calibration. (40 min)
- [ ] 2.4 Harness: continue the rung after an unmeasured run; report it in `summarize()`. (15 min)
- [ ] 2.5 Harness: Xvfb expand detector per task 1.5. (20 min)
- [ ] 2.6 App: apply the branch that task 1.6 selects. Record the functions changed. (60 min)
- [ ] 2.7 Build the candidate. Record the SHA-256 and the build time.
- [ ] 2.8 Harness selftests on niri, Xwayland, sway and Xvfb. Fix detector or injector faults before any scored run. (10 min)

## 3. Verify

- [ ] 3.1 Static checks: `cargo fmt --check --all`; `cargo test --locked -p v2ray-rs-ui --lib -- --test-threads=2` with and without `--no-default-features`; `cargo clippy --workspace --all-targets --all-features -- -D warnings`; `bash -n` on each changed script; `python3 -m py_compile` on the two Python files. (20 min)
- [ ] 3.2 G15 hard leg: niri and Xwayland, 5 scored runs per build. Require median p95 <= 50 ms, >= 20% faster than GTK, zero lost actions. (30 min)
- [ ] 3.3 G15 soft leg: Xvfb and sway, recorded. Require a measured Xvfb rung. (30 min)
- [ ] 3.4 G1 to G14, G16 and G17 on the candidate. (about 90 min)
- [ ] 3.5 Push. Require a green CI run for the revision. Then G18 in a clean checkout. (about 35 min)

## 4. Record

- [ ] 4.1 Add the requalification section to `qualification.md`: revision, digests, both clocks, per-rung table with per-step p50 and p95, workload rates, injector duration, limitations and disposition. (20 min)
- [ ] 4.2 Check tasks with result notes. Update Current decision in `design.md`. Update the note of release task 2.2 in `switch-linux-releases-to-gpui/tasks.md`. (10 min)
- [ ] 4.3 `openspec validate requalify-gpui-linux-latency --type change --strict --no-interactive`. Check every relative link in the new section. Commit `docs(qualify): record the latency requalification`. (10 min)

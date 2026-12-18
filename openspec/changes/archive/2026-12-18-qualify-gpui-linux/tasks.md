# Tasks

Checked items record prior work on the cited inputs. A new release candidate requires fresh evidence under section 4.

## 1. Freeze the comparison

- [x] 1.1 Record the baseline commit, display hosts, fixture seed, scripts, budgets and measurement method in a qualification report. Check stock GTK startup offline, then replay identical synthetic inputs twice through a release-mode GTK test driver and compare counts. Verify no real profile writes or backend launches.
- [x] 1.2 Profile the GTK workload and try a targeted refresh or batching fix in an isolated copy. Capture the original and optimized traces and document the better baseline.
- [x] 1.3 Reproduce the locked GPUI dependency check from design.md in an isolated manifest. Save the lock, compiler versions and errors. Verify the root manifest, lock and `cargo metadata --no-deps` workspace membership are unchanged.
- [x] 1.4 Compare plain GPUI with a compatible control set, inspect renamed packages, features, licenses and audit results. Build and link the selected release harness twice from its lock. Record unsupported controls and ownership cost. *(G17 passed on `331677e3ca`: 882 crates, 39 direct, 245 renamed edges, 94 duplicate groups, controls and ownership recorded in [qualification.md](qualification.md#control-set-and-ownership-cost); two clean linked builds exited 0, digests recorded; audit exited 0 with 14 allowed warnings.)*
- [x] 1.5 Test the proposed compiler in a disposable workspace copy with the normal CI gates, pinned backends and musl builds. Record the compiler decision, unresolved blockers and any required build image updates. *(Run on `13aec6cb` after CI run `50281517739` succeeded. Check, test, clippy and the three musl builds exited 0 on toolchain 1.100.0. Decision: proceed. No blockers. Evidence: `trial/fullapp/evidence/13aec6cb9993-c07d9e493c2f/compiler/`.)*

## 2. Exercise a representative slice

- [x] 2.1 Build the fixture-only split view, expandable sources, editable modal, log tail and simulated cancel/retry actions. Replay the GTK event stream and assert identical final visible values, acknowledgements and bounded history.
- [x] 2.2 Verify native Wayland, X11, software rendering and scale changes per design.md. Attach actual backend, adapter and before/after frames. Prove an unreachable display and unavailable adapter cannot produce false passes. *(G1-G5 passed on `331677e3ca`: niri native Wayland at 1x/1.25x, Xwayland, Xvfb llvmpipe, nested sway, and failure paths.)*
- [x] 2.3 Exercise EN/RU controls with keyboard, IME, clipboard, portal cancellation, light/dark mode and Orca. Record focus order, roles, names, state and invocation results on both backends. *(G6-G11 passed on `331677e3ca`: keyboard EN/RU, screen reader, IME preedit/commit, clipboard, portal cancel fallback, and themes on Xvfb, Xwayland, niri and sway.)*
- [x] 2.4 Exercise tray host present, absent and lost, repeated restore, suspend/resume, renderer loss and SIGTERM during simulated writes. Assert no duplicate window, lost edit or stranded process. *(G12-G14 passed on `331677e3ca`: tray restore paths, suspend/resume renderer loss, and SIGTERM during writes; lifecycle network-loss leg measured with `cap_net_admin`.)*
- [x] 2.5 Collect matched launch, input, RSS, hidden CPU and size results with the trial workload. Publish raw measurements and the comparison against the predeclared budgets. *(Attempt `89a9d78433a0-03368ddd2a45`, candidate `03368ddd`: G15 niri 56.7 to 61.7 ms on 3 of 5 runs against the 50 ms budget, Xvfb rung failed, niri rung incomplete; G16 startup 466 ms vs 4493 ms, RSS 243 MB vs 1277 MB, idle 0.00% vs 2.23%. See [qualification.md](qualification.md#full-application-requalification-2026-12-18).)*

## 3. Decide

- [x] 3.1 Record pass, hold or reject against every requirement with reproducible commands, dependency pins, limitations and the chosen controls. Record the release hold for missing evidence. Keep the original trial isolated from production.

## 4. Requalify the full application

- [x] 4.1 Isolate records by revision and candidate digest. Replay a partial run against old passing rows and verify it cannot certify a different binary.
- [x] 4.2 Restore the design workload of 200 log lines and 100 keyed updates per second. Verify matched fixtures, controls and the faster GTK baseline. Resolve niri window detection. *(Workload restored and niri window detected in attempt `89a9d78433a0-03368ddd2a45`; niri produced 3 measured runs. GTK ran at 198.4 to 199.6 lines/s, below the 200 lines/s floor, and the harness accepted it. The corrected harness enforces both floors on both builds and scores from the pre-injection clock; it is not latency-measured.)*
- [x] 4.3 Repeat G1 through G18 on one candidate. Require five measured runs per build on each hardware backend, median p95 <=50 ms, >=20% improvement and zero lost actions. Retain raw results and record missing gates on failure. *(Ran on candidate `03368ddd`. G1 to G14, G16 and G17 pass. G15 fails: niri exceeds 50 ms on every measured run and has 3 of 5 runs, Xvfb is not measured, Xwayland passes only on the harness clock. G18 fails on its CI leg. Raw results are under `trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/`.)*
- [x] 4.4 Link the verdict and digests to release task 2.2. Keep publication blocked on any failed or missing result. *(Verdict FAIL (Hold) linked from release task 2.2; publication stays blocked. Archived on 2026-12-18 by maintainer order with the failure recorded.)*

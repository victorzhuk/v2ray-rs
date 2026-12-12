# Tasks

## 1. Freeze the comparison

- [x] 1.1 Record the baseline commit, display hosts, fixture seed, scripts, budgets and measurement method in a qualification report. Check stock GTK startup offline, then replay identical synthetic inputs twice through a release-mode GTK test driver and compare counts. Verify no real profile writes or backend launches.
- [x] 1.2 Profile the GTK workload and try a targeted refresh or batching fix in an isolated copy. Capture the original and optimized traces and document the better baseline.
- [x] 1.3 Reproduce the locked GPUI dependency check from design.md in an isolated manifest. Save the lock, compiler versions and errors. Verify the root manifest, lock and `cargo metadata --no-deps` workspace membership are unchanged.
- [ ] 1.4 Compare plain GPUI with a compatible control set, inspect renamed packages, features, licenses and audit results. Build and link the selected release harness twice from its lock. Record unsupported controls and ownership cost.
- [ ] 1.5 Test the proposed compiler in a disposable workspace copy with the normal CI gates, pinned backends and musl builds. Record the compiler decision, unresolved blockers and any required build image updates.

## 2. Exercise a representative slice

- [x] 2.1 Build the fixture-only split view, expandable sources, editable modal, log tail and simulated cancel/retry actions. Replay the GTK event stream and assert identical final visible values, acknowledgements and bounded history.
- [ ] 2.2 Verify native Wayland, X11, software rendering and scale changes per design.md. Attach actual backend, adapter and before/after frames. Prove an unreachable display and unavailable adapter cannot produce false passes.
- [ ] 2.3 Exercise EN/RU controls with keyboard, IME, clipboard, portal cancellation, light/dark mode and Orca. Record focus order, roles, names, state and invocation results on both backends.
- [ ] 2.4 Exercise tray host present, absent and lost, repeated restore, suspend/resume, renderer loss and SIGTERM during simulated writes. Assert no duplicate window, lost edit or stranded process.
- [ ] 2.5 Collect matched launch, input, RSS, hidden CPU and size results with the trial workload. Publish raw measurements and the comparison against the predeclared budgets.

## 3. Decide

- [x] 3.1 Record pass, hold or reject against every requirement with reproducible commands, dependency pins, limitations and the chosen controls. Verify any missing result blocks GPUI adoption from `add-gpui-shell` onward. Remove temporary build output and verify the production tree is unchanged by the trial.

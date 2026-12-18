# GPUI migration decision and rollout

## Current decision

**Hold publication.** The [full application requalification](qualification.md#full-application-requalification-2026-12-18)
failed on revision `89a9d78` with candidate `03368ddd`. Niri latency is 56.7 to 61.7 ms on 3 of 5 runs
against the 50 ms budget. The Xvfb rung failed and the Xwayland pass holds only on the harness clock.
G16 and G17 pass. G18 has no CI run. G1 to G14 pass.
Cargo already selects GPUI in the source tree. The shell and workflow changes are archived.
Their completion does not establish qualification.

The shell and feeder review fixes have no latency measurement. The verdict is FAIL (Hold).
The maintainer archived the change on 2026-12-18 with the failure recorded. The archive is not a pass.
The next requalification needs a new candidate and the corrected harness.
Use fresh output for each revision and candidate digest. Never merge earlier gate rows into a new candidate summary.
A partial run can diagnose a failure. Acceptance requires the complete matrix, including both G15 legs, on one candidate.

## Original trial context

**Recommendation as of 2026-12-12 — run the Linux trial. Hold the production port.** The shipping app works with GTK. A faster scrolling list alone would be a weak reason to give up mature desktop controls. Test a targeted GTK improvement against a representative GPUI slice before funding the port.

At `6d66905`, `crates/ui/src` has 35 tracked Rust files, 27,301 lines including tests and 295 test annotations. Preferences accounts for 9,340 lines. The other eight crates contain no direct Rust references to the current widget toolkit. The hard part is inside `app/mod.rs` and `app/bootstrap.rs`, where persistence, session teardown, D-Bus and window lifetimes meet. Keep the nine-crate graph.

## Goals / Non-Goals

Decide whether an official [Zed GPUI](https://github.com/zed-industries/gpui) build can deliver a measurable benefit on supported Linux desktops with a maintainable control library. Keep the trial outside `crates/*`, with its own `[workspace]`, target and lockfile. No access to real subscriptions, settings, network backends or privileged helpers. No new platforms, visual redesign, protocol changes or claimed speedup.

## Decisions

### Resolve the compiler and component family first

The [upstream policy](https://github.com/zed-industries/gpui#pre-10-status) promises no MSRV. The [upstream toolchain](https://github.com/zed-industries/gpui/blob/main/rust-toolchain.toml) currently pins 1.100.0. In an empty temporary edition-2024 library with `rust-version = "1.93"`, the isolated dependency check ran against the published family from [commit 531fd5d](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9).

```toml
[dependencies]
gpui = "=0.3.0"
gpui_platform = { version = "=0.3.0", default-features = false, features = ["wayland", "x11"] }
```

Resolve once with `cargo +1.93.1 generate-lockfile`. For each compiler run `cargo +VERSION check --locked --target x86_64-unknown-linux-gnu` on that graph. Use `cargo tree --locked -i oo7` to check the Linux dependency chain.

| Compiler | Observed result |
| --- | --- |
| 1.93.1, the repo pin | Rejected before compilation. `gpui_platform_linux` selects `oo7 0.7.3`, which declares Rust 1.95. |
| 1.95.0 | `gpui-macros 0.3.0` fails with E0658 at `derive_inspector_reflection.rs:169` on `trim_prefix`. |
| 1.100.0 | Dependency check passed. The empty consumer produced an unused dependency warning. |

This establishes one working compiler for that check. Linking, actual controls, GUI startup, the lowest workable Rust version, workspace resolution and release builds remain untested. Start with 1.100.0. Verify the supported compiler in both the trial and a disposable copy of the workspace including the musl helper builds. A higher floor requires an explicit project decision before integration. Keep GTK if the floor must stay at 1.93 and no maintained compatible set passes.

### Ecosystem shortlist

The [awesome-gpui catalog](https://zed-industries.github.io/awesome-gpui/) snapshot contained 285 apps, 39 libraries, nine tools and three resources. The shortlist prioritizes editing, keyed updates and Linux window lifetime. No dependency has been adopted.

| Project | Decision and reason |
| --- | --- |
| [GPUI](https://gpui.rs/docs/) and [Linux platform](https://gpui.rs/docs/platforms/linux/) | Baseline for native windows, entities, actions, lists and rendering. Use both display backends. Evaluate plain GPUI for shell and rows. |
| [Longbridge GPUI Kit](https://github.com/longbridge/gpui-kit) (catalog entry `gpui-component`) | First choice to trial for inputs, dialogs, resizable panes and virtualized lists. [Published 0.13.0](https://docs.rs/crate/gpui-kit/0.13.0) points to `gpui-pre` and `gpui-pre-platform` 0.3.16, while [repository main](https://github.com/longbridge/gpui-kit/blob/main/Cargo.toml) pins official 0.3.0. These create different Rust types. Require a compatible published release for adoption. A pinned development revision may demonstrate feasibility only. |
| [gpui-tea](https://github.com/inkwadra/gpui-tea/blob/main/Cargo.toml) | Its message/update approach resembles Relm4, but the reviewed manifest resolves GPUI from the Zed monorepo. Use plain Rust transitions to keep GTK tests usable and avoid another runtime. |
| [gpui-kit-grid](https://github.com/GigLaboCom/gpui-kit-grid) and [gpui-form](https://github.com/stayhydated/gpui-form) | Keyed row update and form references. Defer adoption. Two-level expandable lists and delayed write failures need custom behavior regardless of widget choice. |
| [Verve](https://github.com/wangdiandao/verve) | Closest workflow analogue for proxy subscriptions and a background core. Its Windows target provides no evidence for Linux tray, package or input behavior. |
| [starlink-tray](https://github.com/DFanso/starlink-tray) | Useful demo-data and window-lifetime reference. Its WebKitGTK embedding needs X11 or XWayland. Keep our existing `ksni` service for native Wayland. |

Check package **names, sources and versions** in `cargo metadata --locked` including renamed crates, plus `cargo tree -e features`. A duplicate-version report alone misses aliases. Keep control wrappers small and private to the GPUI adapter. If no compatible kit passes, estimate the cost of direct controls including text editing, accessibility, focus and IME. Hold the change if that implies maintaining a custom text editor or a permanent fork.

### Trial design and proposed acceptance budgets

Run a stock GTK release against a disposable, offline profile for a startup and layout sanity check. For the load comparison, use release-mode test drivers in disposable copies. Replay the same timestamped snapshot, probe and log inputs at each renderer's service boundary. Disable live effects in both drivers. Measure event submission to visible frame with the same external input and capture method. Check final state and counts against the trace. Keep the GTK render path unchanged for the first run, then optimize only the measured row refresh or log batching bottleneck. Use the faster of the two GTK medians.

Match font, scale, viewport, release flags and fixture seed. Separate cold launches, warm interaction and hidden idle. The following budgets govern subsequent attempts.

| Exercise | Evidence needed to pass |
| --- | --- |
| Linux matrix | Native Wayland on an Arch/CachyOS GPU session at 1× and fractional scale, X11 on hardware and Xvfb with a verified software adapter in CI. Also run a nested Wayland compositor with X11 unset. Record actual backend, adapter, driver, scale and frame after an input action. |
| Large workspace | 100 sources × 100 nodes, duplicate labels, a 10,000-line ring and 200 lines/s plus 100 keyed probe updates/s for 60 s. Drive the same expansion, scroll, edit and cancellation script with ≥200 inputs per run, five runs per host. Count missed and late events. |
| Justification | Compare the median of five per-run p95 input-to-visible-update latencies on hardware. Require ≥20% improvement over the best GTK run set on the primary workload, ≤50 ms p95 on both hardware backends and zero lost control actions. No timing claims from synthetic headless tests. |
| Cost | Over ten matched launches per build, median time to interactive ≤1.2× GTK. Steady RSS after the load ≤1.25× GTK. Hidden idle over 60 s ≤ GTK + 1 percentage point of one core. Record CPU, GPU memory where available, binary size and clean build time separately. |
| Usability | EN/RU, Cyrillic and composed input, selection, clipboard, keyboard-only navigation, modal focus return, light/dark, resize, file selection via portal with cancel/error, and [AT-SPI with Orca](https://gpui.rs/docs/app/accessibility/) including names, values, actions and errors. |
| Recovery | Hide/restore ten times with and without a tray host, host loss, invalid display, missing GPU, suspend/resume, renderer loss, and SIGTERM during pending work. No stranded background session, hang, edit loss or silent headless success. |

## Risks / Trade-offs

- A standalone demo can win by doing less work. Replay the same recorded events and compare the resulting row values, log tail and cancellation acknowledgements. Repeat the benchmarks on the complete GPUI build before release.
- Software startup and recovery after GPU loss differ. Test both. XWayland does not count as a native Wayland run. A missing target puts the decision on hold.
- Upstream API churn can erase a performance win. Record dependency costs, licenses, compiler and adapter risks. Re-run the gates on renderer upgrades.

## Migration Plan

This table records the original sequence. The current decision above governs release eligibility.

| Stage | Change | Exit condition | Stop or rollback |
| --- | --- | --- | --- |
| 1 | `qualify-gpui-linux` | Reproducible, affordable control stack, accepted compiler, benefit and every required desktop check | Record hold or rejection and keep GTK. Carry forward useful GTK fixes separately. |
| 2 | `extract-desktop-controller` | Headless state tests and existing joined GTK cases agree | Revert controller wiring alone. |
| 3 | `add-gpui-shell` | Isolated preview passes Linux lifecycle and renderer checks alongside the default GTK build | Drop the optional dependency and pin change together. |
| 4 | `port-gpui-workflows` | Complete opt-in client passes parity, race and profile round-trip tests | Keep GTK as default. Block GPUI publication. |
| 5 | `switch-linux-releases-to-gpui` | Package checks and rollback rehearsal pass. Keep GTK as an optional source build after GPUI promotion | Restore the previous verified package after orderly shutdown. |

A hold means missing evidence or a remediable gap. Reject if a required platform, acceptable toolchain or control set proves infeasible, or if the simpler GTK fix removes the measured advantage. Record the result even if the remaining changes are withdrawn.

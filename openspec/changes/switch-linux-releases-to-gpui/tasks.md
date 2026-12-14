# Tasks

## 1. Stage unpublished packages

- [x] 1.1 Confirm the stage 4 parity report and record the last published GTK release, verified hashes, package sources and rollback commands in `docs/RELEASE.md`. Retrieve and launch the actual rollback artifact. *(Published GTK `v0.22.1` tarball matched its sidecar and documented digest. The binary passed displayless `--help`, mapped a native Wayland window, and exited 0 on SIGTERM in a bounded container.)*
- [x] 1.2 Add a non-publishing candidate build to the release workflow and Makefile. Inspect its enabled features, check the glibc ceiling, compare the ordinary GTK build and confirm neither the release nor AUR job can publish candidate outputs.
- [x] 1.3 Audit linked and dynamically loaded dependencies on clean hosts. Replace GTK packaging in the candidate AppImage, inspect the extracted payload, verify the existing helper split and exercise `scripts/stage-dist.sh` with both catalogs and desktop assets. *(Verified on `d58a061` via CI run `49156550187`: `GPUI candidate AppImage` passed on GTK-free `debian:trixie` with zero GTK libs, static musl `v2ray-rs-netctl`/`v2ray-rs-antidpi`, no `v2ray-rs-run`, and intact desktop/icons/`en_US`+`ru_RU` `.mo` assets.)*
- [x] 1.4 Prepare both Arch recipes and Debian metadata for the candidate. Validate all asset paths, perform a frozen source build in a clean Arch chroot and install each recipe separately. *(Passed in bounded `archlinux:base`: only Rust `1.100.1` was installed, and the `stable` probe failed as expected. Both recipes built, installed, passed `--help` and the zero-GTK linkage check, and removed cleanly. No debug or leftover packages were installed.)*
- [x] 1.5 Update `scripts/install.sh` and `scripts/install-appimage.sh` with version-aware runtime guidance and checks. Extend fixtures for current and historical releases, missing dependencies and unchanged prefixes on failure. Run `make test-installers`.

## 2. Prove compatibility and rollback

- [x] 2.1 Add mandatory X11 and native Wayland package tests on Debian 13 for the tarball and Ubuntu 24.04 for the AppImage. Verify CLI output, interactive frames, translated Preferences and clean SIGTERM exit. Prove a missing renderer or display fails the job. *(Verified on `d58a061` via CI run `49156550187`: both `GPUI candidate tarball smoke` on GTK-free `debian:trixie` (58s) and `GPUI candidate AppImage smoke` on GTK-free `ubuntu:24.04` (46s) passed `--help`, fail-closed missing-display, X11 + native Wayland rendered frames with `Ctrl+,` Russian Preferences delta, and clean `SIGTERM` exit 0.)*
- [ ] 2.2 Repeat the qualification matrix on the full application, including real hardware, tray restore, keyboard and screen reader access and performance budgets. Attach results to the tested revision and artifact hashes. *([Full application results](../qualify-gpui-linux/qualification.md#full-application-on-wayland-2026-12-14): AMD Wayland launch, missing-display rejection, AT-SPI registration, startup, RSS and window-open idle CPU passed. Tray activation did not restore a window. Keyboard, input-to-frame latency, tray-only idle CPU and end-to-end screen reader use remain unverified.)*
- [x] 2.3 Automate the sequential GTK to GPUI to GTK fixture rehearsal. Verify saved edits, untouched values, stable IDs, profile compatibility and released locks. Confirm a deliberately incompatible fixture blocks promotion.

## 3. Promote together

- [x] 3.1 With all evidence passing, set `gpui-ui,geodata-fetch` as defaults and align Makefile, package metadata, installers and release jobs. Update README, AGENTS.md, contributor and architecture docs. Verify default builds on a GTK-free host, the optional GTK build on its own host and all-features Clippy. *(Passed in bounded containers: default, GTK and headless checks; all-features Clippy; GPUI and GTK tests; isolated sing-box routing (10 runs, six passes each); installer and namespace checks; `make dist` with zero GTK linkage; GTK-free Debian 13 build and `--help`; both Arch recipes. Actionlint passed. ShellCheck reported no new findings after the assertion fix.)*
- [ ] 3.2 Gate publication on the tagged revision's package checks and existing CI, including audit, backend, routing and installer tests. Run a non-publishing rehearsal and verify a failed check prevents release and AUR jobs.
  - Initial manual rehearsal `49341985937` on `6bbba79` failed Clippy dependency installation and Debian tarball X11 smoke. Release and AUR jobs were skipped.
  - Manual rehearsal `49348703298` on `9a8ffb3` passed quality, static helpers, tarball, AppImage, Debian and Ubuntu X11 + Wayland smoke, and both Arch package installs. Push CI `49348702000` passed on the same revision. Release and AUR jobs were skipped on the branch dispatch.
  - Qualification of the tagged revision and proof that a failed tag gate blocks release and AUR jobs remain open.
- [ ] 3.3 Record the first published GPUI version and digests through the normal release process. Verify the installed command, desktop launcher and upgrade path from the previous package. Document any regressions and the rollback decision.

## 4. Retire the temporary frontend choice

- [ ] 4.1 At the next release candidate review, repeat package and rollback checks and record the blocking issue count. Defer retirement on failure and exercise the rollback runbook.
- [ ] 4.2 After a passing review, remove GTK views, Relm4, obsolete GResource build steps and both frontend flags. Refresh the lockfile and remove obsolete CI and documentation paths. Verify default and all-features builds without GTK tooling, repeat the package matrix and retest historical installer selection.

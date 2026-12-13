# Tasks

## 1. Stage unpublished packages

- [ ] 1.1 Confirm the stage 4 parity report and record the last published GTK release, verified hashes, package sources and rollback commands in `docs/RELEASE.md`. Retrieve and launch the actual rollback artifact. *(Runbook and verified GitHub Release `v0.22.1` SHA-256 digests recorded in `docs/RELEASE.md`; launching the downloaded `v0.22.1` artifact on a graphical host remains open.)*
- [x] 1.2 Add a non-publishing candidate build to the release workflow and Makefile. Inspect its enabled features, check the glibc ceiling, compare the ordinary GTK build and confirm neither the release nor AUR job can publish candidate outputs.
- [ ] 1.3 Audit linked and dynamically loaded dependencies on clean hosts. Replace GTK packaging in the candidate AppImage, inspect the extracted payload, verify the existing helper split and exercise `scripts/stage-dist.sh` with both catalogs and desktop assets. *(Local ELF `NEEDED` audit, static musl helper split, `scripts/stage-dist.sh` staging, and non-publishing `gpui-candidate-appimage` workflow job in `.github/workflows/release.yml` added; clean-host CI execution remains open.)*
- [ ] 1.4 Prepare both Arch recipes and Debian metadata for the candidate. Validate all asset paths, perform a frozen source build in a clean Arch chroot and install each recipe separately. *(Candidate `pkg/archlinux/gpui/{PKGBUILD,bin/PKGBUILD}`, `[package.metadata.deb.variants.gpui]` in `crates/ui/Cargo.toml`, `scripts/check-pkgbuild-version.sh` parity, and non-publishing `gpui-candidate-arch` job added; clean-chroot CI execution remains open.)*
- [x] 1.5 Update `scripts/install.sh` and `scripts/install-appimage.sh` with version-aware runtime guidance and checks. Extend fixtures for current and historical releases, missing dependencies and unchanged prefixes on failure. Run `make test-installers`.

## 2. Prove compatibility and rollback

- [ ] 2.1 Add mandatory X11 and native Wayland package tests on Debian 13 for the tarball and Ubuntu 24.04 for the AppImage. Verify CLI output, interactive frames, translated Preferences and clean SIGTERM exit. Prove a missing renderer or display fails the job. *(Added `scripts/smoke-gpui-package.sh`, GPUI window title/app_id + POSIX SIGTERM clean shutdown in `crates/ui/src/gpui_app/live.rs`, and `gpui-candidate-{tarball,appimage}-smoke` workflow jobs; CI execution on Debian 13 / Ubuntu 24.04 containers remains open.)*
- [ ] 2.2 Repeat the qualification matrix on the full application, including real hardware, tray restore, keyboard and screen reader access and performance budgets. Attach results to the tested revision and artifact hashes.
- [x] 2.3 Automate the sequential GTK to GPUI to GTK fixture rehearsal. Verify saved edits, untouched values, stable IDs, profile compatibility and released locks. Confirm a deliberately incompatible fixture blocks promotion.

## 3. Promote together

- [ ] 3.1 With all evidence passing, set `gpui-ui,geodata-fetch` as defaults and align Makefile, package metadata, installers and release jobs. Update README, AGENTS.md, contributor and architecture docs. Verify default builds on a GTK-free host, the optional GTK build on its own host and all-features Clippy.
- [ ] 3.2 Gate publication on the tagged revision's package checks and existing CI, including audit, backend, routing and installer tests. Run a non-publishing rehearsal and verify a failed check prevents release and AUR jobs.
- [ ] 3.3 Record the first published GPUI version and digests through the normal release process. Verify the installed command, desktop launcher and upgrade path from the previous package. Document any regressions and the rollback decision.

## 4. Retire the temporary frontend choice

- [ ] 4.1 At the next release candidate review, repeat package and rollback checks and record the blocking issue count. Defer retirement on failure and exercise the rollback runbook.
- [ ] 4.2 After a passing review, remove GTK views, Relm4, obsolete GResource build steps and both frontend flags. Refresh the lockfile and remove obsolete CI and documentation paths. Verify default and all-features builds without GTK tooling, repeat the package matrix and retest historical installer selection.

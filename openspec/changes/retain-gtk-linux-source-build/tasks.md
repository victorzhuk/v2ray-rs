# Tasks

## 1. Verify the optional GTK frontend

- [x] 1.1 Verify the documented locked release build on a GTK-capable Linux host. Confirm GTK starts with an isolated profile and GPUI is absent from the selected build. *(Verified with `gtk-only` `232be7b44ff1`: `readelf -d` links `libadwaita-1.so.0` and `libgtk-4.so.1`, `cargo tree --locked -e normal` excludes `gpui-kit`, and `launch-check.json` passed on Xvfb with `window_found: true`, `processes: 1`, `gtk_mapped: true`, `exit_status: 0`.)*
- [x] 1.2 Record the GTK-only check and test results and the all-features Clippy result for the tested revision. The jobs exist in `.github/workflows/ci.yml`. Launch the combined build on a disposable profile and verify only GPUI starts. *(CI run `50493987646` at `928b56e27940` passed all-features Clippy, UI feature matrix, and optional GTK tests. Combined build `1dae83bfb356` passed `launch-check.json` on Xvfb with `window_found: true`, `processes: 1`, `gtk_mapped: false`, `exit_status: 0`.)*

## 2. Verify release separation

- [x] 2.1 At promotion, confirm the default build and packages work without GTK tooling or runtime libraries. Reuse the matching revision and package results from `switch-linux-releases-to-gpui` tasks 2.2 and 3.1. *(Verified via certified `928b56e27940` matrix in [qualification](../archive/2026-12-20-qualify-gpui-release-candidate/qualification.md) and GTK-free Release rehearsal `50621131814` at `d7e1cb1214a542675f9b22b98a40107fdef6f82e`: tarball, AppImage, Debian 13/Ubuntu 24.04 smoke, and both Arch packages passed.)*
- [ ] 2.2 At the next candidate review after the first published GPUI release, repeat package and rollback checks, including installer selection for `V2RAY_RS_VERSION<=0.22.1`. Record blocking regressions and exercise rollback on failure. Keep GTK source support in either case.

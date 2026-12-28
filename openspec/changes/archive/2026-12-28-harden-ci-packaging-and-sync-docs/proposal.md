# Proposal

## Why

The release and CI pipelines, installers, Cargo manifests, core integration test gates, docs, and canonical specs contain verified security, reliability, and consistency gaps: both release installers interpolate `$PREFIX` unescaped inside double-quoted shell expressions in `setup_path` (shell injection on special prefixes); `release.yml` grants `contents: write` at workflow level inherited by build/test/AUR jobs; `stamp-release-pkgbuilds.sh` ignores `sha256sum` exit codes and mutates `PKGBUILD-bin` before verifying `PKGBUILD`; `smoke-gpui-package.sh` treats hangs (`124`) and crashes (`>=126`) as passing; `tarball-smoke` overwrites and skips testing the uploaded `install.sh`; two `v2ray-rs-core` integration tests are silently skipped by `cargo test -p v2ray-rs-core`; `v2ray-rs-netctl` inherits `tokio` `full`; GitHub Actions are unpinned; `crates/ui` pulls `gpui-kit` unconditionally in `[dev-dependencies]`; and several docs and canonical OpenSpec scenarios contradict the current implementation.

## What Changes

- Escape `"`, `$`, `` ` ``, and `\` in `write_env_sh`, `write_env_fish`, and `add_source_line` across `scripts/install.sh` and `scripts/install-appimage.sh` (adding special-prefix `setup_path` tests in `scripts/test-installers.sh`), split `EXIT` vs `INT`/`TERM` traps so signals exit non-zero, canonicalize `$PREFIX` (or reject relative `V2RAY_RS_INSTALL_DIR`) before `is_nosuid` and desktop `Exec=`, guard `install_license` on piped `curl | sh` (or bundle `LICENSE` inside AppImage), and drop `%U` from `.desktop` (or align `CliArgs`).
- Narrow `.github/workflows/release.yml` and `aur-publish.yml` to top-level `permissions: contents: read` with `contents: write` solely on the `release` job; pin GitHub Actions to 40-char commit SHAs with version comments.
- Fix `scripts/stamp-release-pkgbuilds.sh` to capture `sha256sum` exit status before `awk`, stage both rewritten recipes inside `$assets` with `0644`, validate both before moving either into place, and avoid word-splitting temp paths.
- Fix `scripts/smoke-gpui-package.sh` to fail on exit `0`, timeout (`124`), and signal/command errors (`>=126`), asserting expected error exit `1`; remove the redundant `gen-installer.sh` call in `release.yml` `tarball-smoke` so the uploaded `install.sh` is tested directly.
- Fix build/test/dependency hygiene: remove `#![cfg(feature = "test-utils")]` from `crates/core/tests/{dns_suffix_heal,routing_rules_wildcard_roundtrip}.rs` (and drop unused `v2ray-rs-core/test-utils`); gate `gpui-kit` test-support dev-dep in `crates/ui/Cargo.toml`; add `--locked` to `ci.yml` and add per-frontend `clippy -- -D warnings` gates (`gpui-ui` default, `gtk-ui`, `--no-default-features` on `core`/`ui`, `--all-targets`) to `ci.yml` and `Makefile`; remove `features = ["full"]` from workspace `tokio` in root `Cargo.toml` and grant minimal explicit features per crate; remove unused/duplicate Cargo deps (`serde`, `rustls`, dup `tokio`/`tempfile` in `subscription`; dup `uuid` in `process`; `gtk-ui`-gate `ipnet` in `ui`); fix single-quote nit in `scripts/test-arch-hook-namespace.sh`.
- Reconcile stale/contradictory canonical specs and docs: update superseded scenarios in `tun-mode` and `process-lifecycle`, replace `TBD` Purpose placeholders in `antidpi-integration`/`antidpi-preferences-ui`, drop `(delta)` from `system-tray` title, document `[antidpi].domains` in `app-persistence`, fix inverted scenario heading in `subscription-update`, and sync `docs/ARCHITECTURE.md`, `AGENTS.md`, `docs/RELEASE.md`, `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, `README.md`, `CONTRIBUTING.md`, `Makefile help`, and `PKGBUILD` comments.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-packaging`: enforce shell-escaped `setup_path`, signal-safe traps, canonical prefix checks, piped `LICENSE` guard, least-privilege CI permissions, SHA-pinned Actions, verified/atomic `stamp-release-pkgbuilds.sh`, strict `smoke-gpui-package.sh` exit-code checks, direct testing of the uploaded `install.sh`, and synced release/architecture docs.
- `workspace-architecture`: remove `tokio` `full` from privileged/minimal crates, remove unused/duplicate Cargo deps, gate `gpui-kit` test-support, enable `v2ray-rs-core` integration tests without `test-utils`, and add per-feature Clippy CI gates.
- `process-lifecycle`: align superseded `Config-triggered restart` and `TUN route recovery after unclean shutdown` scenarios with explicit **Apply & Restart** and ownership-journal recovery contracts.
- `tun-mode`: align superseded `xray-down` and `recover` scenarios in `Privileged route helper for xray` with exact journaled cleanup and refusal of automatic destructive sing-box recovery.

## Impact

Scoped to `.github/workflows/`, `scripts/`, `pkg/archlinux/`, `Cargo.toml` manifests, `Makefile`, `crates/core/tests/`, `docs/`, `AGENTS.md`, `README.md`, `CONTRIBUTING.md`, and canonical OpenSpec spec reconciliation. Recommended to apply after Changes 1 and 2 clear existing `crates/ui` and `crates/core` compiler warnings so the new per-feature Clippy CI gates turn green immediately.

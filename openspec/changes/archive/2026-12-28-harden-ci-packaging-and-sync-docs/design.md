# Design: CI, Packaging, Manifests, and Docs Hardening

## Context

`v2ray-rs` ships a GPUI tarball, AppImage, Arch source/binary PKGBUILDs, and generated POSIX `sh` installers, backed by GitHub Actions CI, release, and AUR workflows. Audit checks found shell-escaping and signal-trap gaps in the installers, over-broad `contents: write` permissions and unpinned Actions in CI, fail-open behavior in `stamp-release-pkgbuilds.sh` and `smoke-gpui-package.sh`, silently skipped `core` integration tests, `tokio` `full` bloat in `netctl`/`tray`, and drift between docs/specs and actual code.

## Goals / Non-Goals

**Goals:**
- Harden root- and user-run installers against special-character `$PREFIX` injection, piped CWD `LICENSE` leaks, and non-exiting signal traps.
- Enforce least-privilege workflow tokens, SHA-pinned Actions, verified/atomic PKGBUILD stamping, strict smoke exit checks, and testing of the real uploaded `install.sh` artifact.
- Slim workspace `tokio` features and clean up unused/duplicate Cargo deps and skipped `core` integration tests.
- Reconcile stale specs and docs so repository guidance matches manifests, workflows, and runtime behavior.

**Non-Goals:**
- Changing runtime Rust behavior in `core`, `process`, `subscription`, `tray`, or `ui` (handled by Changes 1–5).
- Publishing or tagging a new release.

## Decisions

### 1. Installer escaping, traps, prefix canonicalization, and `LICENSE`
- Add a shared POSIX shell-escaping helper in `scripts/install.sh` and `scripts/install-appimage.sh` escaping `\`, `"`, `$`, and `` ` `` (after optional leading `$HOME/` substitution) before writing to `env`, `env.fish`, and shell rc files. Test special-character prefixes with `setup_path` enabled in `scripts/test-installers.sh`.
- Split `trap` into `EXIT` cleanup and `INT`/`TERM` cleanup-plus-`exit 130/143`.
- Reject relative `V2RAY_RS_INSTALL_DIR` (or canonicalize `$PREFIX`) before `is_nosuid` and desktop `Exec=` generation.
- Guard `install_license` on `[ -f "$0" ]` (skipping shell binary names on `curl | sh` piped runs), or bundle `LICENSE` inside the AppImage.
- Drop `%U` from the generated AppImage `.desktop` entry (matching `CliArgs`, which accepts no positional URLs).

### 2. Least-privilege CI, SHA-pinned Actions, and release scripts
- Set `permissions: contents: read` at the top of `.github/workflows/release.yml` and `.github/workflows/aur-publish.yml`; grant `permissions: contents: write` solely on the `release` job.
- Pin GitHub Actions across `ci.yml`, `release.yml`, and `aur-publish.yml` to 40-char commit SHAs with trailing version comments.
- In `scripts/stamp-release-pkgbuilds.sh`: capture `sha256sum -b` output into a shell variable before parsing with `awk`, stage rewritten `PKGBUILD` and `PKGBUILD-bin` inside `$assets` with mode `0644`, validate both staged files before moving either into place, and track cleanup paths without space word-splitting.
- In `scripts/smoke-gpui-package.sh`: capture the no-display run exit status and fail on `0`, `124` (timeout), and `>= 126` (command error / signal crash), asserting exit `1`.
- In `release.yml` `tarball-smoke`, remove the redundant `gen-installer.sh` invocation so the downloaded `install.sh` artifact is executed directly.

### 3. Manifest slimming, test discovery, and feature-matrix Clippy
- Remove `#![cfg(feature = "test-utils")]` from `crates/core/tests/dns_suffix_heal.rs` and `crates/core/tests/routing_rules_wildcard_roundtrip.rs`, and remove the unused `test-utils` feature from `core`, `process`, and `subscription` manifests.
- Replace unconditional `gpui-kit` dev-dependency in `crates/ui/Cargo.toml` with feature-gated test support so GTK-only and headless test builds omit GPUI/XCB/xkbcommon.
- Replace `tokio = { version = "1", features = ["full"] }` in root `Cargo.toml` with minimal explicit features per crate (`netctl`: `rt`, `macros`, `net`; `tray`: `rt`, `sync`; others only what they use).
- Remove unused `serde` and move `rustls` to `[dev-dependencies]` in `crates/subscription/Cargo.toml`; drop duplicate `tokio`/`tempfile` in `subscription` and duplicate `uuid` in `process`; gate `ipnet` under `gtk-ui` in `crates/ui/Cargo.toml`.
- Add `--locked` to `ci.yml:40,50`, check `--no-default-features --all-targets`, check `gpui-ui` and `gtk-ui` without `geodata-fetch`, and add per-feature `clippy --locked -- -D warnings` gates to `ci.yml` and `Makefile`.
- Remove inner single quotes inside single-quoted `bash -c '...'` in `scripts/test-arch-hook-namespace.sh`.

### 4. Spec and documentation sync
Update superseded scenarios in `openspec/specs/tun-mode/spec.md` and `openspec/specs/process-lifecycle/spec.md` via this change's delta specs, and during apply fix editorial residue in `antidpi-integration`, `antidpi-preferences-ui`, `system-tray`, `app-persistence`, and `subscription-update`. Sync `docs/ARCHITECTURE.md`, `AGENTS.md`, `docs/RELEASE.md`, `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, `README.md`, `CONTRIBUTING.md`, `Makefile help`, and `pkg/archlinux/{,bin/}PKGBUILD` comments.

## Risks / Trade-offs

- Enabling strict per-feature Clippy CI gates depends on Changes 1 and 2 clearing existing warnings in `crates/ui` and `crates/core`; apply this change last (or land the Clippy gate commit after Changes 1 and 2).
- Narrowing `tokio` features requires verifying every crate's normal and test targets (`--all-features`, default, `gtk-ui`, `--no-default-features`, and musl helper targets) compile cleanly.

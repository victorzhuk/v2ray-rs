# Tasks

## 1. Installer Security and Hygiene

- [x] 1.1 Add POSIX shell-escaping for `"`, `$`, `` ` ``, and `\` in `write_env_sh`, `write_env_fish`, and `add_source_line` across `scripts/install.sh` and `scripts/install-appimage.sh`, and add special-prefix `setup_path` tests in `scripts/test-installers.sh`; verify with `scripts/test-installers.sh`.
- [x] 1.2 Split `EXIT` and `INT`/`TERM` traps so signals exit non-zero, canonicalize `$PREFIX` (or reject relative `V2RAY_RS_INSTALL_DIR`) before `is_nosuid` and desktop `Exec=` generation, guard `install_license` on piped `curl | sh` runs, and drop `%U` from generated `.desktop` (or align `CliArgs`); verify with `scripts/test-installers.sh`.

## 2. CI Security, Stamping, and Smoke Checks

- [x] 2.1 Set top-level `permissions: contents: read` in `.github/workflows/release.yml` and `.github/workflows/aur-publish.yml`, granting `contents: write` exclusively on the `release` job; pin GitHub Actions across `ci.yml`, `release.yml`, and `aur-publish.yml` to 40-char commit SHAs with version comments; verify YAML syntax and permissions audit.
- [x] 2.2 Fix `scripts/stamp-release-pkgbuilds.sh` to capture `sha256sum` exit status before `awk`, stage both rewritten recipes inside `$assets` with mode `0644`, validate both staged files before replacing either destination, and avoid space word-splitting cleanup paths; verify with `scripts/test-installers.sh` (adding failure tests for `sha256sum` and second-recipe validation).
- [x] 2.3 Fix `scripts/smoke-gpui-package.sh` to fail on exit `0`, timeout (`124`), or signal/command errors (`>= 126`), asserting expected error exit `1`; remove redundant `gen-installer.sh` execution in `.github/workflows/release.yml` `tarball-smoke` so the uploaded `install.sh` artifact runs directly; fix inner single quotes in `scripts/test-arch-hook-namespace.sh`; verify with `scripts/test-arch-hook-namespace.sh` and smoke exit-code test.

## 3. Cargo Manifests, Test Discovery, and Feature-Matrix Clippy

- [x] 3.1 Remove `#![cfg(feature = "test-utils")]` from `crates/core/tests/dns_suffix_heal.rs` and `crates/core/tests/routing_rules_wildcard_roundtrip.rs` and remove unused `test-utils` feature entries in `core`, `process`, and `subscription` `Cargo.toml`; verify `cargo test --locked -p v2ray-rs-core` executes both test files.
- [x] 3.2 Remove `features = ["full"]` from workspace `tokio` in root `Cargo.toml` and assign minimal explicit features per crate (`netctl`: `rt`, `macros`, `net`; `tray`: `rt`, `sync`); remove unused `serde` and move `rustls` to `[dev-dependencies]` in `subscription`, drop duplicate `tokio`/`tempfile` in `subscription` and duplicate `uuid` in `process`, gate `ipnet` under `gtk-ui` in `ui`, and feature-gate `gpui-kit` test-support dev-dep in `crates/ui/Cargo.toml`; verify with `cargo metadata --locked --no-deps` and feature-matrix builds.
- [x] 3.3 Add `--locked` to `ci.yml:40,50`, check `--no-default-features --all-targets` and frontends without `geodata-fetch`, and add per-feature `clippy --locked -- -D warnings` gates to `.github/workflows/ci.yml` and `Makefile` (land after Changes 1 and 2 clear existing warnings); verify locally with the matching `cargo clippy` commands.

## 4. Docs and Canonical Spec Editorial Sync

- [x] 4.1 Replace `TBD` Purpose placeholders in `openspec/specs/antidpi-integration/spec.md` and `antidpi-preferences-ui/spec.md`, remove `(delta)` from `system-tray/spec.md` title, add `[antidpi].domains` to `app-persistence/spec.md`, and fix the inverted scenario heading in `subscription-update/spec.md`; verify with `openspec validate --all --strict`.
- [x] 4.2 Sync `docs/ARCHITECTURE.md`, `AGENTS.md`, `docs/RELEASE.md`, `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, `README.md`, `CONTRIBUTING.md`, `Makefile` `help`, and `pkg/archlinux/{,bin/}PKGBUILD` comments against actual manifests, workflows, and code; verify `scripts/check-pkgbuild-version.sh` and `scripts/test-qualification.sh`.

## 5. Verification

- [x] 5.1 Run `scripts/test-installers.sh`, `scripts/test-arch-hook.sh`, `scripts/test-qualification.sh`, `scripts/check-pkgbuild-version.sh`, and the full per-feature `cargo clippy --locked` matrix and confirm all pass.

## Workflow follow-up

- Archive the change after implementation, review, and verification pass (note: apply after Changes 1 and 2 so strict per-feature Clippy passes cleanly).

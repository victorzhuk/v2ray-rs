# Package Linux daemon services

## Why

Separating `v2ray-rsd` and `v2ray-rsctl` only delivers an idiomatic Linux OS service once distributions, installers, and AppImage packages ship hardened systemd units, SysV init scripts, `sysusers.d`/`tmpfiles.d` definitions, helper capability hooks, Makefile/CI coverage, and updated documentation. Existing desktop upgrades must also stay non-disruptive by installing system services disabled by default.

## What Changes

- Add idiomatic Linux OS service definitions under a versioned packaging directory (for example `assets/services/` or `pkg/services/`):
  - systemd system unit (`v2ray-rsd.service`) using `Type=notify`, `User=v2ray-rs`, `Group=v2ray-rs`, and filesystem/network hardening that preserves `setcap` helper execution (explicitly omitting `NoNewPrivileges=yes`).
  - systemd user unit (`v2ray-rsd.service`) for per-user XDG sessions.
  - `sysusers.d/v2ray-rs.conf` (creating dedicated `v2ray-rs` service user/group and `v2ray-rs-bypass` account) and `tmpfiles.d/v2ray-rs.conf` (creating `/run/v2ray-rs`, `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `/var/cache/v2ray-rs` with `v2ray-rs:v2ray-rs` `0700`/`0750` ownership).
  - SysV LSB init script (`/etc/init.d/v2ray-rsd`) launching `v2ray-rsd --system` as `v2ray-rs:v2ray-rs` with PID file and UDS readiness verification.
- Install system service units disabled by default across Arch (`pkg/archlinux/PKGBUILD`, `pkg/archlinux/bin/PKGBUILD`, `pkg/archlinux/v2ray-rs.install`), Debian (`crates/ui/Cargo.toml` `[package.metadata.deb]` or package metadata), and tarball (`scripts/install.sh` / `scripts/stage-dist.sh`) so upgrading desktop users remain on their XDG profile until opting into system mode.
- Ship `v2ray-rsd` and `v2ray-rsctl` alongside `/usr/bin/v2ray-rs` and privileged helpers in Arch, Debian, and tarball releases, and bundle `v2ray-rsd` inside the AppImage (the `appimage` job in `.github/workflows/release.yml`) so AppImage auto-spawn works out of the box without system installation.
- Update root `Makefile` (per-crate targets for `protocol`, `daemon`, `cli` and `dist` staging), CI/release workflows, package smoke scripts, and repository documentation (`AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, `CONTRIBUTING.md`).

## Capabilities

### New Capabilities

- `linux-os-services`: Systemd system/user units, `sysusers.d`, `tmpfiles.d`, and SysV init script contracts for running `v2ray-rsd` as an idiomatic Linux service, disabled by default on install.

### Modified Capabilities

- `release-packaging`: Extend Arch, Debian, tarball, AppImage, Makefile, CI, package smoke checks, and documentation requirements to build, package, install, and verify `v2ray-rsd`, `v2ray-rsctl`, and Linux OS service definitions while keeping `/usr/bin/v2ray-rs` as the GUI binary and preserving `v2ray-rs` group helper boundaries.

## Impact

- Depends on `separate-daemon-ipc-and-service`, `add-daemon-cli-client`, and `migrate-gui-to-daemon-client`.
- Touches `pkg/`, `scripts/`, `Makefile`, `.github/workflows/`, `crates/ui/Cargo.toml` (`[package.metadata.deb]`), `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, and `CONTRIBUTING.md`.
- Adds automated verification for systemd unit syntax (`systemd-analyze verify` where available), SysV script shellcheck/readiness smoke, Arch/tarball/AppImage payload validation, and non-disruptive upgrade checks.

# Tasks

## 1. Linux OS Service Definitions (`pkg/services/`)

- [x] 1.1 Create `pkg/services/systemd/v2ray-rsd.service` (`Type=notify`, `User=v2ray-rs`, `Group=v2ray-rs`, `ExecStart=/usr/bin/v2ray-rsd --system`, `Restart=on-failure`, `TimeoutStopSec=30`, compatible hardening that preserves `NoNewPrivs: 0` so `setcap` helpers execute) and `pkg/services/systemd/v2ray-rsd.user.service`.
- [x] 1.2 Create `pkg/services/sysusers/v2ray-rs.conf` (`v2ray-rs` service user/group and `v2ray-rs-bypass`) and `pkg/services/tmpfiles/v2ray-rs.conf` (`/run/v2ray-rs` `0750`, `/var/lib/v2ray-rs` `0755 root:root`, private runtime, config, data, state and cache `0700 v2ray-rs:v2ray-rs`).
- [x] 1.3 Create POSIX SysV LSB init script `pkg/services/sysv/v2ray-rsd` (`start`, `stop`, `restart`, `status`) launching `v2ray-rsd --system --pid-file` as `v2ray-rs:v2ray-rs` with bounded PID and UDS readiness wait plus env-overridable paths for unprivileged CI testing.

## 2. Arch, Debian, Tarball, AppImage, Makefile, and CI Integration

- [x] 2.1 Update `pkg/archlinux/PKGBUILD`, `pkg/archlinux/bin/PKGBUILD`, and `pkg/archlinux/v2ray-rs.install` to build/install `v2ray-rsd`, `v2ray-rsctl`, systemd system/user units, `sysusers.d`, and `tmpfiles.d` (disabled by default), ensure `v2ray-rs` service user/group provisioning, and print opt-in system service + `v2ray-rsd import-user-data` instructions.
- [x] 2.2 Update `[package.metadata.deb]` in `crates/ui/Cargo.toml` to include `v2ray-rsd`, `v2ray-rsctl`, systemd system/user units, `sysusers.d`, `tmpfiles.d`, and `/etc/init.d/v2ray-rsd` (disabled by default).
- [x] 2.3 Update root `Makefile` (per-crate `build-*`/`test-*` targets for all 12 crates + `dist` staging), `scripts/stage-dist.sh`, `scripts/install.sh` (version-gated validation for `v2ray-rsd`/`v2ray-rsctl`, service template staging without auto-enabling system services, uninstall cleanup), and the `appimage` job in `.github/workflows/release.yml` (bundle `v2ray-rsd` beside `v2ray-rs` for user auto-spawn).
- [x] 2.4 Update `.github/workflows/ci.yml`, `.github/workflows/release.yml`, and `scripts/smoke-gpui-package.sh` to build/test `protocol`, `daemon`, and `cli`, validate systemd/SysV assets, and exercise installed GUI + auto-spawned `v2ray-rsd` + `v2ray-rsctl status` in package smoke runs.

## 3. Documentation and Verification

- [x] 3.1 Update `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, and `CONTRIBUTING.md` to reflect the 12-crate workspace DAG, `v2ray-rsd`/`v2ray-rsctl`/`v2ray-rs` separation, systemd/SysV setup, `v2ray-rsd import-user-data`, and updated package inventories.
- [x] 3.2 Run `shellcheck` on `pkg/services/sysv/v2ray-rsd` and installer scripts, validate systemd units (`systemd-analyze verify` where available and assert no `NoNewPrivileges=yes` or implicit NNP-enabling directive), run unprivileged SysV init lifecycle smoke test against an isolated `v2ray-rsd`, and run `scripts/test-installers.sh`, `scripts/test-arch-hook.sh`, `scripts/check-pkgbuild-version.sh`, and `scripts/test-qualification.sh`.
- [x] 3.3 Test fresh and opted-in upgrades, stale SysV state, effective systemd helper access, Arch binary and Debian payloads. Run isolated headless package checks for detach, reattach and explicit stop. Verify rollback after lock release.

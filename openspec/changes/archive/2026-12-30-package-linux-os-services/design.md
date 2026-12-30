# Design: Package Linux OS Services (`systemd` and `SysV`)

## Context

See `proposal.md` for motivation. After `separate-daemon-ipc-and-service`, `add-daemon-cli-client`, and `migrate-gui-to-daemon-client` land, the workspace produces three primary user-facing executables (`v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs`) plus the three privileged helpers (`v2ray-rs-netctl`, `v2ray-rs-antidpi`, `v2ray-rs-run`). This change adds idiomatic Linux service definitions and integrates them into Arch, Debian, tarball, AppImage, Makefile, CI, and documentation without breaking existing desktop upgrades.

## Goals / Non-Goals

**Goals:**
- Ship production-ready systemd system and user units, `sysusers.d`, `tmpfiles.d`, and a SysV LSB init script under one canonical source location (`pkg/services/`).
- Preserve file-capability execution (`v2ray-rs-netctl`, `v2ray-rs-antidpi`, `setcap` backends) under hardened non-root systemd and SysV execution.
- Install system services disabled by default so upgrading desktop users remain seamlessly on their existing XDG profile.
- Ship `v2ray-rsd` and `v2ray-rsctl` in Arch, Debian, and tarball packages, and bundle `v2ray-rsd` in the AppImage so user-mode auto-spawn works out of the box.

**Non-Goals:**
- Adding OpenRC, runit, macOS `launchd`, or Windows Service wrappers in this change.
- Splitting Debian `.deb` output into separate `-daemon`/`-gui` packages immediately (keep current single `.deb` metadata valid while documenting headless server tarball/manual install; multi-package Debian control split can follow if needed).

## Decisions

### 1. Canonical Service Asset Layout (`pkg/services/`)
- **Choice**: Store tracked service definitions under `pkg/services/`:
  - `pkg/services/systemd/v2ray-rsd.service` (system unit)
  - `pkg/services/systemd/v2ray-rsd.user.service` (installed as `usr/lib/systemd/user/v2ray-rsd.service`)
  - `pkg/services/sysusers/v2ray-rs.conf` (installed as `usr/lib/sysusers.d/v2ray-rs.conf`)
  - `pkg/services/tmpfiles/v2ray-rs.conf` (installed as `usr/lib/tmpfiles.d/v2ray-rs.conf`)
  - `pkg/services/sysv/v2ray-rsd` (SysV LSB init script targeting `/etc/init.d/v2ray-rsd`, mode `0755`)
- **Rationale**: Single source of truth consumed by Arch PKGBUILDs, `.deb` metadata, `scripts/stage-dist.sh`, and CI lint/verify scripts.

### 2. Systemd Unit Hardening Compatible with `setcap` Helpers
- **Choice**: Configure `pkg/services/systemd/v2ray-rsd.service` with:
  - `Type=notify`, `ExecStart=/usr/bin/v2ray-rsd --system`, `User=v2ray-rs`, `Group=v2ray-rs`, `Restart=on-failure`, `RestartSec=3`, `TimeoutStopSec=30` (enough for backend SIGTERM 5s + SIGKILL + netctl 10s teardown).
  - Keep `UMask=0077` and explicitly set socket mode 0660. Verify writable service directories, private runtime files and effective helper capabilities in the installed unit.
  - Reject directives that enable `NoNewPrivileges` directly or indirectly. Verify the running service before accepting hardening settings.
- **Rationale**: On Linux, `PR_SET_NO_NEW_PRIVS` silently suppresses file capabilities (`cap_net_admin`, `cap_net_raw`) on `execve`, which would break `v2ray-rs-netctl`, `v2ray-rs-antidpi`, `xray`, and `sing-box`! Design explicitly requires verifying `NoNewPrivs: 0` in `/proc/<pid>/status` during service smoke verification!

### 3. SysV LSB Init Script (`pkg/services/sysv/v2ray-rsd`)
- **Choice**: POSIX `/bin/sh` LSB script using `start-stop-daemon` (standard on Debian/Devuan/Ubuntu/Alpine SysV) with `--chuid v2ray-rs:v2ray-rs --background --exec /usr/bin/v2ray-rsd -- --system --pid-file "$PIDFILE"`, ensuring `/run/v2ray-rs` exists (`0750 v2ray-rs:v2ray-rs`) before start, then polling up to 10s for both `$PIDFILE` liveness and a successful versioned status request against the expected system socket. `stop` verifies service identity before it sends `SIGTERM` with a 20s wait before reporting failure. Supports env overrides (`V2RAY_RS_BIN`, `V2RAY_RS_RUN_DIR`, `V2RAY_RS_ARGS`) so CI can test the script unprivileged without root or `/etc/init.d`.

### 4. Installer and Packaging Parity
- **Arch (`pkg/archlinux/`)**: Build and install `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, helpers, systemd system/user units, `sysusers.d`, and `tmpfiles.d`. Update `v2ray-rs.install` to keep creating/preserving `v2ray-rs` user/group and `v2ray-rs-bypass`, tighten helpers, preserve existing enablement and leave new installations disabled, and print opt-in system service + `import-user-data` guidance.
- **Tarball (`scripts/stage-dist.sh`, `scripts/install.sh`)**: Stage `bin/{v2ray-rs,v2ray-rsd,v2ray-rsctl,v2ray-rs-netctl,v2ray-rs-run,v2ray-rs-antidpi}` and `share/v2ray-rs/services/{systemd,sysusers,tmpfiles,sysv}`. For user prefix installs (`~/.local`), optionally install the systemd user unit to `$XDG_CONFIG_HOME/systemd/user/` (rewriting `ExecStart=` safely via positional/printf templating, never raw `sed`) disabled by default; for root/system prefix installs, install service templates disabled and print `systemctl` / `update-rc.d` opt-in instructions. Keep version-gated payload checks so older releases still install cleanly.
- **AppImage (the `appimage` job in `.github/workflows/release.yml`)**: Bundle `v2ray-rsd` inside `usr/bin/` beside `v2ray-rs` so sibling-binary auto-spawn works out of the box without system installation.

## Risks / Trade-offs

- **Risk**: A systemd hardening directive implicitly turns on `NoNewPrivileges=yes`, silently breaking `setcap` on `v2ray-rs-netctl` and `xray` → **Mitigation**: Audit every directive in `v2ray-rsd.service` against `systemd.exec(5)` and verify `NoNewPrivs:\t0` + `systemd-analyze verify` in automated tests.
- **Risk**: Tarball user-prefix systemd user unit contains special characters in `$PREFIX` → **Mitigation**: Reuse the escaped/validated absolute-path checks from `scripts/install.sh` and test special-character prefixes in `scripts/test-installers.sh`.
- **Risk**: AppImage size grows slightly by bundling `v2ray-rsd` → **Mitigation**: `v2ray-rsd` shares `core`/`process`/`subscription` with no GUI/Skia/GPUI assets, keeping incremental size modest compared to GPUI.

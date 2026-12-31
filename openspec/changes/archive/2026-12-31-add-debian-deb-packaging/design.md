# Design: Debian `.deb` Packaging and Opt-In `install.sh --deb`

## Context

See `proposal.md` for motivation and `specs/release-packaging/spec.md` for normative behavior contracts.

Currently:
- `.github/workflows/release.yml` builds static musl helpers (`v2ray-rs-netctl`, `v2ray-rs-run`, `v2ray-rs-antidpi`) in `helpers`, then builds dynamic GNU binaries (`v2ray-rs-ui`, `v2ray-rsd`, `v2ray-rsctl`) in `tarball` inside `debian:trixie` (`GLIBC_MAX=2.41`, inherited from the earlier GTK 4.18 floor). The `qualification` gate binds `docs/qualification/vX.Y.Z.json` to the single staged `v2ray-rs` binary SHA-256.
- `crates/ui/Cargo.toml` defines `[package.metadata.deb]` with no maintainer scripts, `target/release/` helper source paths (which are dynamic unless replaced), and tracked `locale/*/LC_MESSAGES/v2ray-rs.mo` paths rather than freshly compiled `.mo` files.
- `scripts/install.sh` installs only tarballs to `$HOME/.local`, never runs `sudo`, verifies `ARTIFACT_SHA256` baked by `scripts/gen-installer.sh`, and prints Arch-only distribution package guidance (`scripts/install-appimage.sh` does the same).
- `pkg/archlinux/v2ray-rs.install` already defines the fail-closed helper privilege provisioning and revocation state machine used by both Arch packages, while Arch's `systemd` package already triggers `daemon-reload` via pacman's `30-systemd-daemon-reload-system.hook`.

## Goals / Non-Goals

**Goals:**
- Ship one certified `amd64` `.deb` (`v2ray-rs-amd64.deb` + `.sha256`) covering Debian 12/13+ and Ubuntu 24.04/26.04+ from the same GNU binary set as the release tarball and AppImage.
- Centralize Debian packaging metadata and maintainer scripts under `pkg/debian/` and build via `scripts/build-deb.sh` + `dpkg-deb -Zxz --root-owner-group --build`.
- Enforce fail-closed helper privilege provisioning, exact capability readback, non-bricking removal/rollback handling, and safe removal/purge semantics.
- Keep `scripts/install.sh` default non-root tarball behavior untouched while offering an opt-in, root-only, digest-verified `--deb` mode with safe reinstall and explicit-only downgrade behavior.

**Non-Goals:**
- GPG-signed APT repository hosting or `/etc/apt/sources.list.d/` configuration.
- `arm64` `.deb` packaging or split `-daemon`/`-gui` Debian packages.
- Automatic enablement or startup of `v2ray-rsd.service` or `/etc/init.d/v2ray-rsd`.
- Modifying `pkg/archlinux/v2ray-rs.install` or `scripts/test-arch-hook.sh` (Arch's `systemd` alpm hook already handles `daemon-reload`).
- Creating system FHS workspace directories (`/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `/var/cache/v2ray-rs`, `/run/v2ray-rs`) inside `postinst` (kept opt-in via `sudo systemd-tmpfiles --create` or SysV `start`).
- Invoking `sudo` inside `scripts/install.sh`.

## Decisions

### 1. Lower the GNU Release Build Floor to `debian:bookworm` (`GLIBC_MAX=2.36`)
- **Choice**: Switch `tarball`, `tarball-smoke` (display name `Tarball smoke (Debian 12, X11 + Wayland)`), and `appimage` job containers in `.github/workflows/release.yml` from `debian:trixie` to `debian:bookworm` (changing `libfuse2t64` to `libfuse2` in `appimage`), set `GLIBC_MAX: '2.36'`, set `prefix-key: v1-bookworm` on `tarball`'s `Swatinem/rust-cache` step so `trixie`-built C/FFI objects linked against glibc > `2.36` cannot poison `bookworm` builds, and run both `readelf -d` (valid ELF, zero `libgtk-4`/`libadwaita`) and `objdump -T` (`GLIBC_MAX=2.36`) on `target/release/v2ray-rs-ui`, `target/release/v2ray-rsd`, and `target/release/v2ray-rsctl`.
- **Rationale**: GPUI no longer requires GTK 4.18 / libadwaita 1.7. Building once on `debian:bookworm` produces a single qualified binary set usable on Debian 12 (`2.36`), Debian 13 (`2.41`), Ubuntu 24.04 (`2.39`), and Ubuntu 26.04+ without multiplying Rust build jobs or splitting `docs/qualification/vX.Y.Z.json` across multiple binary digests.
- **Alternative rejected**: Per-distro `.deb` builds (2x-4x compile time, multiple assets, breaks single-SHA qualification); keeping `debian:trixie` (`2.41` excludes Debian 12 and Ubuntu 24.04 LTS); `ubuntu:24.04` (`2.39` drops Debian 12 for no material gain over `bookworm`).

### 2. Repack the Verified Release Tarball with `dpkg-deb` (`pkg/debian/` + `scripts/build-deb.sh`)
- **Choice**: Remove `[package.metadata.deb]` from `crates/ui/Cargo.toml`. Store Debian metadata and hooks in `pkg/debian/{control.in,conffiles,postinst,prerm,postrm}`. Build via `scripts/build-deb.sh --tarball <path> --version <ver> --out <dir>` under `umask 022` using `dpkg-deb -Zxz --root-owner-group --build`.
- **Asset mapping from extracted tarball tree (`v2ray-rs-<raw-ver>-x86_64-linux/`)**:
  - `bin/{v2ray-rs,v2ray-rsd,v2ray-rsctl,v2ray-rs-netctl,v2ray-rs-run,v2ray-rs-antidpi}` -> `usr/bin/*` (`0755`)
  - `share/v2ray-rs/services/systemd/v2ray-rsd.service` -> `usr/lib/systemd/system/v2ray-rsd.service` (`0644`)
  - `share/v2ray-rs/services/systemd/v2ray-rsd.user.service` -> `usr/lib/systemd/user/v2ray-rsd.service` (`0644`)
  - `share/v2ray-rs/services/sysusers/v2ray-rs.conf` -> `usr/lib/sysusers.d/v2ray-rs.conf` (`0644`)
  - `share/v2ray-rs/services/tmpfiles/v2ray-rs.conf` -> `usr/lib/tmpfiles.d/v2ray-rs.conf` (`0644`)
  - `share/v2ray-rs/services/sysv/v2ray-rsd` -> `etc/init.d/v2ray-rsd` (`0755`, listed in `DEBIAN/conffiles`)
  - `share/applications/com.github.v2ray-rs.desktop` -> `usr/share/applications/com.github.v2ray-rs.desktop` (`0644`)
  - `share/icons/hicolor/{scalable/apps/com.github.v2ray-rs.svg,symbolic/apps/com.github.v2ray-rs-symbolic.svg,256x256/apps/com.github.v2ray-rs.png}` -> `usr/share/icons/hicolor/...` (`0644`)
  - `share/locale/{en_US,ru_RU}/LC_MESSAGES/v2ray-rs.mo` -> `usr/share/locale/...` (`0644`)
  - `LICENSE` -> `usr/share/doc/v2ray-rs/copyright` (`0644`)
- **Control fields (`pkg/debian/control.in`)**:
  - `Package: v2ray-rs`, `Version: @VERSION@`, `Section: net`, `Priority: optional`, `Architecture: amd64`, `Maintainer: Victor Zhuk <zhuk@pm.me>` (matching public repository git history and Debian Policy `deb-control(5)`), `Homepage: https://github.com/victorzhuk/v2ray-rs`, `Installed-Size: @INSTALLED_SIZE@` (computed via `du -sk` on the staged root excluding `DEBIAN/`).
  - `Depends: libc6 (>= 2.36), libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libfontconfig1, fonts-dejavu-core, libdbus-1-3, libcap2, libcap2-bin, passwd`. (`libgcc-s1` matches `readelf -d` `NEEDED` on all three GNU binaries; `gpui-pre-linux` enables `wayland-backend` `client_system`+`dlopen` and `wayland-cursor`.)
  - `Recommends: libvulkan1 | libegl1, mesa-vulkan-drivers | libgl1-mesa-dri, pkexec | policykit-1`. (`pkexec` is listed first because `policykit-1` was dropped in Debian 13 `trixie` and is transitional on Bookworm/Ubuntu 24.04.)
  - `Suggests: v2ray | xray | sing-box, systemd`.
  - `Description:` (mandatory per `deb-control(5)` / `dpkg-deb --build`): short synopsis line plus indented extended description covering the GPUI desktop client, daemon, CLI, and proxy backends.
- **Pre-pack hygiene, validation, and integrity inside `scripts/build-deb.sh`**:
  - Set `umask 022` and enforce `0755` on `DEBIAN/` and all staged directories, `0644` on `DEBIAN/{control,conffiles,md5sums}`, and `0755` on `DEBIAN/{postinst,prerm,postrm}` so builds under restrictive `umask 0077` cannot fail `dpkg-deb`.
  - Validate the expected tarball root directory `v2ray-rs-<raw-ver>-x86_64-linux/` exists and reject any missing, empty, non-regular, or symlinked payload file or symlinked parent directory before staging.
  - Map SemVer pre-release `-` to Debian `~` (for example, `0.24.0-rc.1` -> `0.24.0~rc.1`) so `dpkg` orders pre-releases below final releases, and validate the resulting Debian `Version` matches `^[0-9][A-Za-z0-9.+~-]*$`.
  - Run `readelf -d` on all six binaries: reject unreadable ELFs, reject any `libgtk-4`/`libadwaita` `NEEDED` entry on `usr/bin/v2ray-rs`, `usr/bin/v2ray-rsd`, and `usr/bin/v2ray-rsctl`, and reject any `NEEDED` entry on `usr/bin/v2ray-rs-netctl`, `usr/bin/v2ray-rs-run`, and `usr/bin/v2ray-rs-antidpi`.
  - Generate `DEBIAN/md5sums` covering all regular packaged files outside `DEBIAN/` and conffiles (`etc/init.d/v2ray-rsd`) in sorted order so `dpkg --verify v2ray-rs` passes.
  - Pack with `dpkg-deb -Zxz --root-owner-group --build` (pinning `xz` for deterministic output across Debian and Ubuntu hosts, where Ubuntu otherwise defaults to `zstd`).
  - Write the sidecar from inside `--out` (`cd "$out" && sha256sum -b v2ray-rs-amd64.deb > v2ray-rs-amd64.deb.sha256`) so the sidecar names bare `v2ray-rs-amd64.deb`.
- **Release asset naming**: Versionless `v2ray-rs-amd64.deb` + `.sha256` matches `v2ray-rs-x86_64-linux.tar.gz` and `v2ray-rs-x86_64.AppImage`, allowing `https://github.com/victorzhuk/v2ray-rs/releases/latest/download/v2ray-rs-amd64.deb` without GitHub API or redirect scraping (`dpkg`/`apt` reads `Package` and `Version` from `DEBIAN/control`).
- **Alternative rejected**: Pinning `cargo-deb` with `[package.metadata.deb]` requires downloading/pinning an extra tool in CI and overwriting `target/release/` helpers and `.mo` catalogs prior to `cargo deb --no-build` to avoid dynamic helpers and stale tracked catalogs.

### 3. Fail-Closed POSIX `/bin/sh` Maintainer Scripts (`postinst`, `prerm`, `postrm`)
- **Shared environment hygiene & drift control**: Use `#!/bin/sh` with `# shellcheck shell=dash` (no bashisms; checked with `dash -n` in `ubuntu-latest` CI because `/bin/sh` on Arch is `bash`). Prepend `/usr/sbin:/sbin` to `PATH` at the top of each script because Debian/Ubuntu place `groupadd`, `useradd`, `setcap`, `getcap`, and `update-rc.d` in `/usr/sbin`, which is not always present in minimal `PATH` environments. Keep the shared capability-parsing/revocation helper block identical between `postinst` and `prerm`, verified by a drift check in `scripts/test-deb-hooks.sh`.
- **`postinst`**:
  - Accept `configure` and `dpkg` rollback actions (`abort-upgrade`, `abort-remove`, `abort-deconfigure`) so an aborted removal or deconfiguration after `prerm` restores and re-verifies helper privileges instead of leaving an `installed` package stripped at `0750`. Exit non-zero on unknown actions.
  - Ensure `v2ray-rs` group exists via POSIX `getent group v2ray-rs >/dev/null 2>&1` (capturing exit code: `0` exists, `2` absent -> create with `groupadd --system v2ray-rs`, any other status -> fail closed on NSS error).
  - Ensure `v2ray-rs` service user and `v2ray-rs-bypass` system user exist via POSIX `getent passwd` (`rc=2` -> create, otherwise fail closed on NSS error), passing `--home-dir /nonexistent --no-create-home --shell <nologin>` (`v2ray-rs` also passes `--gid v2ray-rs`), picking the first executable shell from `/usr/sbin/nologin`, `/usr/bin/nologin`, `/sbin/nologin`, `/bin/false`.
  - Run the fail-closed helper privilege baseline and verification state machine (rewritten in POSIX `sh` with no bashisms): verify all three helpers exist as non-symlink regular files, `chown root:v2ray-rs`, `chmod 0750`, verify baseline, grant `cap_net_admin+ep` on `v2ray-rs-netctl`, `cap_net_admin,cap_net_raw+ep` on `v2ray-rs-antidpi`, and `chmod 4750` on `v2ray-rs-run`, then read back and canonicalize `getcap` output (`cap_net_admin=ep` and `cap_net_admin=ep cap_net_raw=ep`) plus `stat` owner/mode. On any failure, call `_revoke_helpers`, report unverified revocation explicitly, and exit `1`.
  - Do **not** run `systemd-tmpfiles --create` inside `postinst` (keeps desktop-only installs free of `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `/var/cache/v2ray-rs`, and `/run/v2ray-rs` side effects, and keeps `deb-smoke` `test-sysv-init.sh` clean).
  - Run best-effort `update-desktop-database` and `gtk-update-icon-cache` if installed (never failing `postinst` if absent).
  - Run best-effort `systemctl daemon-reload` only when `${V2RAY_RS_SYSTEMD_RUN_DIR:-/run/systemd/system}` exists and `systemctl` is available (overridable in tests so stub runs never depend on host PID 1). Never call `systemctl enable`, `start`, `restart`, `stop`, `disable`, `update-rc.d`, or `/etc/init.d/v2ray-rsd start`.
  - Print opt-in guidance for `sudo usermod -aG v2ray-rs "$USER"`, `sudo systemd-tmpfiles --create` (explicitly required before `sudo v2ray-rsd import-user-data` because Debian `dpkg` has no automatic `tmpfiles.d` trigger and `import-user-data` refuses when `/etc/v2ray-rs` does not exist), systemd, and SysV.
- **Non-bricking `_revoke_helpers` postcondition** (shared by `postinst` failure rollback and `prerm remove|deconfigure`):
  - If a helper is missing (non-symlink: `[ ! -e "$_bin" ] && [ ! -L "$_bin" ]`) during `prerm remove|deconfigure`, treat its capability and mode state as absent/clean so a broken or partial install remains removable via `apt remove`. (During `postinst` provisioning failure, missing helpers remain an error.)
  - Accept either `root:v2ray-rs` or `root:root` at mode `0750` (no suid, sgid, or world bits) with verified-absent `getcap` readback as clean revocation. Otherwise a `postinst` failure during `chown` (leaving helpers `root:root`) would cause `_revoke_helpers` and subsequent `apt remove` to fail forever.
  - Still fail closed on failed `setcap -r` or `chmod`, non-zero or diagnostic-stderr `getcap`, any remaining capabilities, or any unexpected owner/mode.
- **`prerm`**:
  - `remove|deconfigure`: run `_revoke_helpers` with the non-bricking postcondition above; exit non-zero if revocation fails or cannot be verified. Retain `v2ray-rs` group, `v2ray-rs` user, `v2ray-rs-bypass` user, `/etc/v2ray-rs`, and `/var/lib/v2ray-rs`. Print notices to disable enabled units and review prior system-backend capabilities manually.
  - `upgrade|failed-upgrade`: no-op (the incoming `postinst configure` re-applies and re-verifies privileges).
  - Unknown actions: exit non-zero.
- **`postrm`**:
  - `remove`: run best-effort `systemctl daemon-reload` only when `${V2RAY_RS_SYSTEMD_RUN_DIR:-/run/systemd/system}` exists, plus best-effort `update-desktop-database` and `gtk-update-icon-cache`.
  - `purge`: remove `/var/cache/v2ray-rs` only if it is a non-symlink directory (`[ -d /var/cache/v2ray-rs ] && [ ! -L /var/cache/v2ray-rs ] && rm -rf -- /var/cache/v2ray-rs`); run best-effort `update-rc.d v2ray-rsd remove >/dev/null 2>&1 || true` when `update-rc.d` exists (Debian Policy §9.3.3.1, cleans dangling `/etc/rc*.d` symlinks after `dpkg` removes `/etc/init.d/v2ray-rsd`); preserve `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `v2ray-rs` group/user, and `v2ray-rs-bypass` user, printing those paths for operators intentionally retiring the service.
  - `upgrade|failed-upgrade|abort-install|abort-upgrade|disappear`: no-op.
  - Unknown actions: exit non-zero.
- **Rationale**: Mirrors `pkg/archlinux/v2ray-rs.install` security invariants while avoiding un-removable `dpkg` states, preserving system daemon configs/subscriptions/routing rules across `remove` and `purge`, and leaving `pkg/archlinux/v2ray-rs.install` untouched (Arch's `systemd` package already triggers `daemon-reload` via pacman's `30-systemd-daemon-reload-system.hook`).

### 4. Opt-In `scripts/install.sh --deb`, `scripts/gen-installer.sh`, and `scripts/install-appimage.sh`
- **Generator (`scripts/gen-installer.sh`)**:
  - Extend CLI signature to `gen-installer.sh VERSION TARBALL_PATH DEB_PATH OUTPUT_PATH`.
  - Check `sha256sum -b` exit status for both `TARBALL_PATH` and `DEB_PATH` before parsing output.
  - Substitute `@VERSION@`, `@SHA256@`, and `@DEB_SHA256@` into `APP_VERSION`, `ARTIFACT_SHA256`, and `DEB_SHA256`, then assert all three shapes (`^[0-9]`, `^[0-9a-f]{64}$`, `^[0-9a-f]{64}$`) and zero remaining `@...@` placeholders.
- **Installer (`scripts/install.sh`)**:
  - Add `--deb` flag and `V2RAY_RS_INSTALL_METHOD` env var (`tarball` default when unset or empty; `deb` opt-in). Reject unknown values for `V2RAY_RS_INSTALL_METHOD`, and reject `--deb` combined with explicit `V2RAY_RS_INSTALL_METHOD=tarball`.
  - Track whether `V2RAY_RS_INSTALL_DIR` was explicitly set via `${V2RAY_RS_INSTALL_DIR+x}` (`_prefix_explicit`). Defer `PREFIX="${V2RAY_RS_INSTALL_DIR:-$HOME/.local}"` and skip `validate_prefix` in `--deb` mode so unset `HOME` under `sudo` and `set -u` never crashes.
  - When method is `deb`:
    1. Reject `--uninstall` (direct user to `sudo apt remove v2ray-rs` or `sudo apt purge v2ray-rs`).
    2. Reject explicit `V2RAY_RS_INSTALL_DIR` and any `V2RAY_RS_INSTALL_USER_UNIT` other than unset, empty, or `0`. Accept `--no-modify-path` / `V2RAY_RS_NO_MODIFY_PATH` as no-ops.
    3. Reject non-root (`id -u != 0`) without downloading or invoking `sudo`, printing the exact `sudo sh -s -- --deb` command.
    4. Reject hosts missing `apt-get`, `dpkg`, `dpkg-deb`, or `dpkg-query`, and enforce Linux `x86_64`/`amd64` via `check_arch`.
    5. Require `uname`, `id`, `mktemp`, `rm`, `chmod`, `awk`, `sha256sum`, and `downloader --check`.
    6. Normalize leading `v` on `V2RAY_RS_VERSION`, then resolve URL from `V2RAY_RS_DOWNLOAD_URL`, else `V2RAY_RS_VERSION`, else pinned `APP_VERSION`, else `/releases/latest/download/v2ray-rs-amd64.deb`.
    7. Verify checksum using `DEB_SHA256` when `baked_digest_applies` holds (matching normalized `V2RAY_RS_VERSION` and no `V2RAY_RS_DOWNLOAD_URL`), else `<url>.sha256` sidecar. Log `v2ray-rs-amd64.deb.sha256` (not the tarball name) and fail closed on missing, malformed, or mismatched digest (including under `--quiet`).
    8. Canonicalize `_tmp_dir` to an absolute path (so a relative `TMPDIR` never causes `apt-get` to treat the path as a package name/regex), then `chmod 0755 "$_tmp_dir"` and `chmod 0644 "$_file"` so Debian's unprivileged `_apt` sandbox user can read the local `.deb`.
    9. Version-aware `apt-get` flags: read candidate version with `dpkg-deb -f "$_file" Version` and query installed `v2ray-rs` status/version with `dpkg-query -W -f='${db:Status-Status} ${Version}' v2ray-rs` (ignoring exit failure when not installed). When currently installed:
       - If candidate equals installed (`dpkg --compare-versions "$cand" eq "$inst"`): pass `--reinstall`.
       - If candidate is older than installed (`dpkg --compare-versions "$cand" lt "$inst"`): pass `--allow-downgrades` **only** when `V2RAY_RS_VERSION` or `V2RAY_RS_DOWNLOAD_URL` was explicitly set; otherwise fail closed without invoking `apt-get` so default/latest runs never silently downgrade a newer local build.
    10. Run `DEBIAN_FRONTEND=noninteractive apt-get install -y <flags> "$_file"`. If that exits non-zero and `dpkg-query` does **not** report `v2ray-rs` in `half-configured` or `unpacked` state, run `DEBIAN_FRONTEND=noninteractive apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y <flags> "$_file"` once; otherwise fail immediately so a fail-closed `postinst` error is not masked or re-triggered.
    11. Clean up `_tmp_dir` on exit, `INT` (`130`), and `TERM` (`143`).
    12. Emit a non-fatal warning if an existing `v2ray-rs`, `v2ray-rsd`, or `v2ray-rsctl` binary outside `/usr/bin` (such as `/usr/local/bin/...`) would shadow `/usr/bin/...` on `PATH` (noting `sudo`'s `PATH` may differ from the caller's shell `PATH`).
  - Update `print_tun_instructions()` for non-root tarball installs in `scripts/install.sh` and `scripts/install-appimage.sh` to mention both Debian/Ubuntu (`sudo sh -s -- --deb`) and Arch (`yay -S v2ray-rs-bin`).

### 5. CI, Release Pipeline, and Verification Depth
Testing follows existing-service-strict depth because maintainer hooks manage Linux file capabilities, setuid bits, and system accounts across Debian and Ubuntu versions.

- **Weston 10 Wayland compatibility (`scripts/smoke-gpui-package.sh`)**:
  - `debian:bookworm` ships Weston 10, which uses `-B x11-backend.so --use-pixman --shell=kiosk-shell.so` instead of Weston 11+'s `-B x11 --renderer=pixman --shell=kiosk`. Detect `--renderer` support from `weston --help` (falling back to Weston 10 flags when absent) so `tarball-smoke` (`debian:bookworm`) and all four `deb-smoke` legs run both X11 and native Wayland.
- **`.github/workflows/release.yml`**:
  - `GLIBC_MAX: '2.36'`; `tarball`, `tarball-smoke` (`Debian 12`), and `appimage` containers use `debian:bookworm` (`libfuse2` in `appimage`).
  - `tarball` sets `prefix-key: v1-bookworm` on `Swatinem/rust-cache`, runs `readelf -d` + `objdump -T` `GLIBC_MAX=2.36` on `v2ray-rs-ui`, `v2ray-rsd`, and `v2ray-rsctl`, confirms `dpkg-deb` is available, builds `v2ray-rs-amd64.deb` + `.sha256` via `scripts/build-deb.sh` right after packing the tarball, passes the `.deb` to `scripts/gen-installer.sh`, and uploads `deb` artifact (`v2ray-rs-amd64.deb`, `v2ray-rs-amd64.deb.sha256`) alongside `tarball`.
  - New `deb-smoke` job (`needs: tarball`, `fail-fast: false`) with matrix `debian:bookworm`, `debian:trixie`, `ubuntu:24.04`, `ubuntu:26.04`:
    1. Download both `tarball` (`install.sh`) and `deb` artifacts; verify `sha256sum -c v2ray-rs-amd64.deb.sha256` and assert the `DEB_SHA256` baked in `install.sh` matches the sidecar digest (because `V2RAY_RS_DOWNLOAD_URL=file://` bypasses the baked digest).
    2. Install only minimal installer prerequisites (`curl`, `ca-certificates`) — never pre-install `.deb` `Depends` or GUI smoke tools before testing the `.deb`.
    3. Verify non-root `install.sh --deb` exits non-zero without invoking `sudo`.
    4. Install `v2ray-rs-amd64.deb` via uploaded `install.sh --deb` (`V2RAY_RS_DOWNLOAD_URL=file://...`) on the clean container.
    5. Assert `/usr/bin/v2ray-rs --help`, `/usr/bin/v2ray-rsd --help`, `/usr/bin/v2ray-rsctl --help`, `dpkg -s v2ray-rs`, `dpkg -L v2ray-rs` inventory, `dpkg --verify v2ray-rs`, `/etc/init.d/v2ray-rsd` in `Conffiles`, zero GTK/libadwaita `NEEDED` on `v2ray-rs`/`v2ray-rsd`/`v2ray-rsctl`, zero `NEEDED` on the three static helpers, `root:v2ray-rs` + `0750`/`4750` + exact `getcap` readback, and disabled services (`test ! -e /run/v2ray-rs`).
    6. Seed sentinel files in `/etc/v2ray-rs` and `/var/lib/v2ray-rs/data`. Strip a capability from `/usr/bin/v2ray-rs-netctl` (`setcap -r`), re-run uploaded `install.sh --deb` (same version -> `--reinstall`), and assert `cap_net_admin=ep` is restored and sentinels stay intact. Build a `0.0.1` fixture `.deb` via `scripts/build-deb.sh` (from a version-bumped copy of the tarball payload), verify explicit downgrade via `V2RAY_RS_DOWNLOAD_URL=file://... install.sh --deb` (`--allow-downgrades`), and upgrade back to the candidate `.deb` via `install.sh --deb` with privileges and sentinels intact.
    7. Install display smoke tools (`xvfb`, `xauth`, `x11-utils`, `xdotool`, `imagemagick`, `weston`, `python3`, `locales`, `dbus`), generate `ru_RU.UTF-8` and `en_US.UTF-8` locales cleanly for both Debian (`/etc/locale.gen` + `locale-gen`) and Ubuntu (`locale-gen ru_RU.UTF-8 en_US.UTF-8`), run `scripts/smoke-gpui-package.sh` on X11 and native Wayland (`ru_RU.UTF-8`, `--ctl /usr/bin/v2ray-rsctl`), and run `scripts/test-sysv-init.sh --daemon /usr/bin/v2ray-rsd --ctl /usr/bin/v2ray-rsctl --script /etc/init.d/v2ray-rsd` as an unprivileged user with a dedicated `/run/v2ray-rs` (`0750`), then remove `/run/v2ray-rs`.
    8. Seed `/var/cache/v2ray-rs/sentinel`. Run `apt-get remove -y v2ray-rs` capturing output; assert output contains `Privilege cleanup verified`, assert `/usr/bin/v2ray-rs-netctl`, `/usr/bin/v2ray-rs-run`, and `/usr/bin/v2ray-rs-antidpi` are gone (`! -e`), and assert `/etc/init.d/v2ray-rsd` conffile, `/etc/v2ray-rs`, `/var/lib/v2ray-rs/data`, `/var/cache/v2ray-rs`, `v2ray-rs` group/user, and `v2ray-rs-bypass` user remain. Run `apt-get purge -y v2ray-rs` and assert `/var/cache/v2ray-rs` and `/etc/init.d/v2ray-rsd` are gone while `/etc/v2ray-rs`, `/var/lib/v2ray-rs/data`, `v2ray-rs` group/user, and `v2ray-rs-bypass` user remain.
  - `release` job adds `deb-smoke` to `needs` (9 gates total), downloads `deb` artifact into `release-assets`, and publishes `v2ray-rs-amd64.deb` + `.sha256`.
- **`.github/workflows/ci.yml`**:
  - `test` runs `make test-installers` (now including `scripts/test-deb-hooks.sh` and `scripts/test-deb-hook-namespace.sh` — the namespace test skips gracefully if `unshare` is unavailable in the Arch container, and runs required with `V2RAY_RS_REQUIRE_NETNS=1` in `routing-acceptance`).
  - `routing-acceptance` (`ubuntu-latest`) installs `shellcheck` (if needed), `dash`, and `dpkg-deb` (`dpkg`), runs `dash -n` on `pkg/debian/{postinst,prerm,postrm}`, runs `shellcheck` on `pkg/debian/{postinst,prerm,postrm}` and `scripts/build-deb.sh`, runs `V2RAY_RS_REQUIRE_NETNS=1 scripts/test-deb-hook-namespace.sh`, and runs a fixture `scripts/build-deb.sh` check verifying `dpkg-deb -I` (`Description:`), `dpkg-deb -c`, `DEBIAN/md5sums`, and `xz` compression member (`control.tar.xz` / `data.tar.xz`).
- **`Makefile`**:
  - Add `deb: dist` (and include `deb` in `.PHONY`) plus help line.
  - Add `scripts/test-deb-hooks.sh` and `scripts/test-deb-hook-namespace.sh` to `test-installers`.
- **`scripts/test-installers.sh`**:
  - Update all five existing `gen-installer.sh` call sites to the 4-arg signature.
  - Update `release-gating` check from 8 gates to 9 gates (including `deb-smoke`) and add `deb-smoke` workflow invariants.
  - Replace `[package.metadata.deb]` check with `pkg/debian/` + `scripts/build-deb.sh` validation and add `install.sh --deb` and `install-appimage.sh` coverage.

## Risks / Trade-offs

- **Risk**: `Swatinem/rust-cache` restores `trixie`-built C/FFI objects into the `debian:bookworm` `tarball` job, tripping `GLIBC_MAX=2.36` → **Mitigation**: Set `prefix-key: v1-bookworm` on `tarball`'s cache step and check `objdump -T` on all three GNU binaries.
- **Risk**: `debian:bookworm` ships Weston 10 (different CLI flags than Weston 11+) and `libfuse2` instead of `libfuse2t64` → **Mitigation**: Detect Weston 10 vs 11+ flags in `scripts/smoke-gpui-package.sh` and install `libfuse2` in the `debian:bookworm` `appimage` job; validate all four smoke legs via branch `workflow_dispatch`.
- **Risk**: `ubuntu:26.04` container tag availability or renamed runtime package in `deb-smoke` → **Mitigation**: Verify image pull and `apt-get` package names during CI bring-up; list `pkexec | policykit-1` in `Recommends` because Debian 13 dropped `policykit-1`.
- **Risk**: Plain `apt-get install -y file.deb` silently no-ops on same version and blocks explicit rollbacks → **Mitigation**: Compare installed vs candidate version in `scripts/install.sh --deb`, pass `--reinstall` on equal version, pass `--allow-downgrades` only when `V2RAY_RS_VERSION` or `V2RAY_RS_DOWNLOAD_URL` is explicitly set, and verify both paths in `deb-smoke`.
- **Risk**: `postinst` `chown` failure or deleted helper causes `prerm remove` to fail permanently, bricking `apt remove` → **Mitigation**: Accept `root:v2ray-rs` or `root:root` at `0750` with verified-absent `getcap` readback during revocation, and treat already-missing non-symlink helpers as absent on `prerm remove|deconfigure`.
- **Risk**: Debian's `_apt` user fails to read a `0700` `mktemp -d` directory or relative `TMPDIR` breaks `apt-get install` → **Mitigation**: Canonicalize `_tmp_dir` to an absolute path and explicitly `chmod 0755 "$_tmp_dir"` and `chmod 0644 "$_file"` before calling `apt-get`; cover both in `scripts/test-installers.sh`.
- **Risk**: Minimal `PATH` without `/usr/sbin` causes `setcap`/`getcap`/`groupadd`/`useradd` lookup failures in `postinst`/`prerm`, and Arch's `sh` (`bash`) misses bashisms → **Mitigation**: Prepend `/usr/sbin:/sbin` to `PATH`, add `# shellcheck shell=dash`, run `dash -n` in `ubuntu-latest` CI, and test with `PATH=/usr/bin:/bin` in `scripts/test-deb-hooks.sh`.
- **Risk**: Removing `[package.metadata.deb]` breaks anyone invoking `cargo deb` locally → **Mitigation**: Document `make deb` / `scripts/build-deb.sh` in `README.md`, `CONTRIBUTING.md`, `docs/RELEASE.md`, and `CHANGELOG.md`.

## Migration Plan

1. Implement `pkg/debian/`, `scripts/build-deb.sh`, `scripts/install.sh`, `scripts/install-appimage.sh`, `scripts/gen-installer.sh`, hook/installer tests, `Makefile`, CI/release workflow updates, and docs.
2. Verify via CI (`.github/workflows/ci.yml`) and a `workflow_dispatch` run of `.github/workflows/release.yml` on the branch before tagging (note: before candidate qualification updates `docs/qualification/vX.Y.Z.json`, the `qualification` job rejects as expected while validating `tarball`, `tarball-smoke`, `deb-smoke`, `appimage`, `appimage-smoke`, `arch-packages`, and `services` without publishing).
3. Qualify the final candidate commit (`docs/qualification/vX.Y.Z.json` matching the `debian:bookworm`-built `v2ray-rs` binary) and tag the next release.
4. **Rollback**: Users on `.deb` downgrade with `sudo env V2RAY_RS_VERSION=<prev> sh install.sh --deb` or `sudo apt-get install --allow-downgrades ./v2ray-rs-amd64.deb` (once an earlier `.deb` is published), or run `sudo apt remove v2ray-rs` and install the pinned tarball (`V2RAY_RS_VERSION=0.22.1 sh install.sh` for GTK rollback). System workspace data in `/etc/v2ray-rs` and `/var/lib/v2ray-rs` plus accounts remain intact across `remove` and `purge`.

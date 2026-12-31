<div align="center">

<img src="assets/v2ray-rs.png" width="256" alt="v2ray-rs">

# v2ray-rs

**A modern Linux desktop GUI for v2ray/xray/sing-box proxy management**

[![Rust](https://img.shields.io/badge/rust-1.100-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Build Status](https://img.shields.io/github/actions/workflow/status/victorzhuk/v2ray-rs/ci.yml)](https://github.com/victorzhuk/v2ray-rs/actions)

</div>

---

## Features

- **Multi-backend**: `v2ray`, `xray`, and `sing-box` - auto-detected from `PATH`, `/usr/bin`, and `/usr/local/bin`
- **Subscriptions**: Fetch and parse from URLs or local files (VLESS, VMess, Shadowsocks, Trojan, sing-box profiles)
- **Routing rules**: GeoIP, GeoSite, domain patterns, and IP CIDR with proxy, direct, and block actions
- **Process supervision**: Async session lifecycle, health tracking with failover, crash recovery, bounded log capture, and fail-closed TUN/Anti-DPI cleanup
- **GPUI desktop UI**: Native Linux desktop interface (X11 and Wayland) with system tray integration
- **XDG compliant**: Full XDG Base Directory layout with isolated runtime profiles and per-directory overrides
- **Real Delay testing**: End-to-end latency probes through each proxy node. Supports `sing-box` via Clash API and `xray`/`v2ray` via ObservatoryService
- **TUN mode**: System-wide transparent proxying for `sing-box` and `xray` via a virtual interface - one-time privilege grant and automatic route recovery after an unclean shutdown
- **Anti-DPI**: Optional NFQUEUE-based DPI circumvention via the external `v2ray-rs-antidpi` helper

---

## Installation

Prebuilt release tarballs and `.deb` packages ship the GPUI client, require **glibc 2.36 or newer** (Debian 12+, Ubuntu 24.04+), and link neither GTK4 nor libadwaita. The host provides `libxcb.so.1`, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libwayland-client0`, `libwayland-cursor0`, fontconfig, D-Bus, and a Vulkan loader with a driver or an EGL stack. Use a native Wayland session or X11, including XWayland.

The desktop client (`v2ray-rs`), daemon (`v2ray-rsd`), and control CLI (`v2ray-rsctl`) ship together in current packages. The desktop client needs a daemon, but you do not have to enable a service: the client can start a user daemon on demand. Quitting the client does not stop the tunnel. Use **Disconnect** or `v2ray-rsctl disconnect`.

**Upgrades:** Quit the desktop client and stop its daemon before replacing the binaries. Use the service manager if one runs the daemon, or `v2ray-rsctl daemon stop` for an on-demand daemon. Wait for it to exit. Upgrade all three binaries together: IPC version 2 rejects version 1 peers. Reload systemd units if applicable, then start the daemon as before. The installer does not restart the daemon, change service enablement, or move your workspace.

### Install script

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh | sh
```

Installs under `$HOME/.local` by default:

| Path | Contents |
| --- | --- |
| `bin/` | `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-antidpi`, `v2ray-rs-run` (root only) |
| `share/applications/` | desktop entry |
| `share/icons/hicolor/` | app and symbolic icons |
| `share/locale/` | `en_US` and `ru_RU` compiled message catalogs |
| `share/licenses/v2ray-rs/LICENSE` | Apache-2.0 license text |
| `share/v2ray-rs/services/` | both systemd units, `sysusers.d` and `tmpfiles.d` fragments, and the SysV init script |
| `env`, `env.fish` | shell snippets adding `bin/` to `PATH` |

Behavior and requirements:

- **Digest verification**: verifies the downloaded archive against the SHA-256 digest baked into the generated installer, falling back to the `.sha256` beside the tarball when pinning a different version or overriding `V2RAY_RS_DOWNLOAD_URL`. If the digest is missing, malformed, or mismatched, the installer exits before unpacking and leaves any existing installation untouched.
- **Pre-write payload validation**: normalizes explicit versions (accepting an optional leading `v` in `V2RAY_RS_VERSION`), validates every required binary (including `v2ray-rs-antidpi` for releases newer than `0.21.0`), desktop entry, icon, message catalog, and `LICENSE` file, and rejects symlinks, empty files, or unreadable files before writing to the prefix.
- **Payload-specific runtime checks**: checks `libxcb.so.1`, `libxkbcommon.so.0`, and `libxkbcommon-x11.so.0` for GPUI releases newer than `0.22.1` without requiring development packages. Explicit pins at or below `0.22.1` run the historical GTK4 (`>= 4.18`) / libadwaita (`>= 1.7`) runtime check instead.
- **PATH handling**: rejects relative `V2RAY_RS_INSTALL_DIR` values, shell-escapes special characters in `env`, `env.fish`, and shell rc source lines, exits non-zero on `SIGINT`/`SIGTERM` after temp cleanup, and adds `bin/` to `PATH` only when missing (appending to `~/.profile`, `~/.bashrc`, and `~/.zshrc` without creating a `~/.bash_profile` that would shadow `~/.profile`).
- **Privileges**: never runs `sudo`. Non-root tarball installs skip `v2ray-rs-run` because setuid requires root ownership, so *Run Command with Bypass* (xray TUN) needs the Debian/Ubuntu `.deb`, the Arch package, or a root install. TUN and Anti-DPI require **Grant TUN Privileges** (or a distribution package).
- **Opt-in Debian/Ubuntu `.deb` mode**: pass `--deb` or set `V2RAY_RS_INSTALL_METHOD=deb` as root (`sudo sh -s -- --deb`) to download, verify (`DEB_SHA256` or `v2ray-rs-amd64.deb.sha256`), and install `v2ray-rs-amd64.deb` via `apt-get`. `--reinstall` is automatic on equal version; `--allow-downgrades` is passed only when `V2RAY_RS_VERSION` or `V2RAY_RS_DOWNLOAD_URL` is explicitly set. `--no-modify-path` / `V2RAY_RS_NO_MODIFY_PATH` are accepted as no-ops; `--deb --uninstall`, `V2RAY_RS_INSTALL_DIR`, and `V2RAY_RS_INSTALL_USER_UNIT=1` are rejected.
- **Uninstall**: stop the daemon and disable any service you enabled before running `--uninstall`. The installer does neither. It removes binaries, desktop assets, and service templates. It removes generated service files only if they still match the templates for that prefix. Workspace data, relocated privileged helpers, and backend capabilities remain.

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh | sudo sh -s -- --deb
V2RAY_RS_INSTALL_DIR=/usr/local sh install.sh   # different prefix (tarball mode)
V2RAY_RS_VERSION=0.22.1 sh install.sh           # pin a historical GTK release (with or without leading v)
V2RAY_RS_NO_MODIFY_PATH=1 sh install.sh         # leave shell rc files alone
sh install.sh -v                                # verbose output
sh install.sh -q                                # quiet output
sh install.sh --no-modify-path                  # leave shell rc files alone
sh install.sh --uninstall                       # remove installed tarball files
```

Supported environment variables: `V2RAY_RS_INSTALL_DIR`, `V2RAY_RS_INSTALL_METHOD` (`tarball` default or `deb`), `V2RAY_RS_VERSION`, `V2RAY_RS_NO_MODIFY_PATH`, `V2RAY_RS_DOWNLOAD_URL`, and `V2RAY_RS_INSTALL_USER_UNIT`.

#### Service file eligibility

The installer accepts stable releases through `0.23.1` without the daemon, CLI, or service templates. For later releases, prereleases, and an unpinned development installer, it requires both binaries and all five templates before any prefix write.

| Install | Generated service files |
| --- | --- |
| Root, canonical prefix `/usr` or `/usr/local` | Both units and both fragments under `$PREFIX/lib/`. The SysV script goes to `/etc/init.d/v2ray-rsd` only if `/etc/init.d` exists. |
| Non-root with `V2RAY_RS_INSTALL_USER_UNIT=1` | `${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/v2ray-rsd.service`; leaves an existing different unit unchanged. |
| Other installs | None; templates stay under `$PREFIX/share/v2ray-rs/services/`. |

If `$PREFIX/bin` contains characters outside `A-Z`, `a-z`, `0-9`, and `._+@:/-`, the installer leaves the templates in `share` without generating service files. It does not provision accounts or enable, start, stop, or disable services.

### Linux services

Choose either a user service or a system service. Do not manage the same system workspace with both systemd and SysV.

- **systemd user:** With the user unit installed, run `systemctl --user daemon-reload` and `systemctl --user enable --now v2ray-rsd.service`. This uses your existing user workspace. No import is needed.
- **systemd system:** With the service files installed, run `sudo systemd-sysusers` and `sudo systemd-tmpfiles --create` to provision the target. Import your user data now if needed. Then run `sudo systemctl daemon-reload` and `sudo systemctl enable --now v2ray-rsd.service`.
- **SysV:** With `/etc/init.d/v2ray-rsd` installed, use `sudo /etc/init.d/v2ray-rsd start`, `stop`, `restart`, or `status` as the respective argument. It requires `start-stop-daemon`. A root `start` provisions missing accounts and directories but does not fix existing ownership or modes. To migrate before the first start, provision the system account and directories first using the supplied fragments above. If those commands are unavailable, provision them manually with the ownership and modes in the fragments. On hosts with `update-rc.d`, run `sudo update-rc.d v2ray-rsd defaults` only if you want boot startup, after migration.

The system service uses `/etc/v2ray-rs` for config, `/var/lib/v2ray-rs/data` for data, `/var/lib/v2ray-rs/state` for state, `/var/cache/v2ray-rs` for cache, and `/run/v2ray-rs/private` for runtime state. To grant socket access, run `sudo usermod -aG v2ray-rs "$USER"` and log in again. Check the service with `v2ray-rsctl --socket /run/v2ray-rs/v2ray-rsd.sock status`. A permission error is not a stopped service.

#### Migrate a user workspace to the system service

1. Quit the GUI so it cannot launch the source daemon. Stop both the source and target daemons as described above and wait for them to exit. Leave the source runtime directory in place.
2. Provision the system workspace as above. Back up the target before replacing any existing data.
3. Run the import before enabling or starting the system service. The example uses default user paths. Substitute the actual config, data, and state directories for your profile.

   ```bash
   sudo v2ray-rsd import-user-data \
     --source-config "$HOME/.config/v2ray-rs" \
     --source-data "$HOME/.local/share/v2ray-rs" \
     --source-state "$HOME/.local/state/v2ray-rs"
   ```

   If the runtime path cannot be inferred, pass `--source-runtime` with the actual source runtime directory, for example `"$XDG_RUNTIME_DIR/v2ray-rs"`. The import copies data without changing the source. It refuses active workspaces and requires `--force` to replace files in a non-empty target. Installing a service never imports data.

**Rollback:** Stop the system daemon first. If you are switching back to user mode, also disable system boot startup. Use `sudo systemctl disable --now v2ray-rsd.service` on systemd, or stop the SysV script and disable its boot registration with `sudo update-rc.d v2ray-rsd disable` where available. To recover an interrupted import, run `sudo v2ray-rsd import-user-data --recover` with the same target directory overrides used for the import. Recovery leaves later edits intact and does not undo a completed import. After a successful import, restore your backup while the system daemon is stopped, or reopen the GUI on the original user workspace.

### AppImage

The AppImage bundles the desktop client, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-antidpi`, gettext catalogs, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libxcb-xkb.so.1`, `libXau.so.6`, and `libXdmcp.so.6`. It does **not** install service files or bundle `v2ray-rs-run`.

The host still provides `libxcb.so.1`, fontconfig, D-Bus, and a Vulkan loader or EGL stack, plus an X11 or Wayland session and an installed proxy backend (`v2ray`, `xray`, or `sing-box`). The image uses FUSE to mount; on systems without FUSE (including Ubuntu 24.04+ unless `libfuse2` is installed), pass `--appimage-extract-and-run` or set `APPIMAGE_EXTRACT_AND_RUN=1`.

```bash
curl -fsSLO https://github.com/victorzhuk/v2ray-rs/releases/latest/download/v2ray-rs-x86_64.AppImage
chmod +x v2ray-rs-x86_64.AppImage
./v2ray-rs-x86_64.AppImage
```

Or let the AppImage installer place it in a user prefix:

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install-appimage.sh | sh
```

```bash
sh install-appimage.sh --version v0.22.1   # pin a version (with or without leading v)
sh install-appimage.sh --uninstall         # remove installed files
sh install-appimage.sh -v                  # verbose
sh install-appimage.sh -q                  # quiet
sh install-appimage.sh --no-modify-path    # leave shell rc files alone
```

Installs under `$HOME/.local` by default:

| Path | Contents |
| --- | --- |
| `bin/v2ray-rs.AppImage` | the image itself, suffix kept so its runtime detects itself |
| `share/applications/` | desktop entry, `Exec=` rewritten to the installed path as one argument |
| `share/icons/hicolor/` | app and symbolic icons |
| `share/licenses/v2ray-rs/LICENSE` | Apache-2.0 license text (local checkout only; skipped on piped `curl \| sh`) |
| `env`, `env.fish` | shell snippets adding `bin/` to `PATH` |

Behavior and requirements:

- **Self-check before prefix writes**: verifies the SHA-256 digest of the AppImage, extracts the desktop entry and icons via `--appimage-extract`, validates the payload, and runs a self-check (`--help`, falling back to `APPIMAGE_EXTRACT_AND_RUN=1`) before modifying the install prefix. A failed check cleans up only the staging download and leaves any existing installation untouched.
- **Runtime library warning**: `install-appimage.sh` warns if `ldconfig` is available and cannot find `libxcb.so.1`.
- **Safe desktop `Exec=` encoding**: rejects relative `V2RAY_RS_INSTALL_DIR` values, shell-escapes special characters in `setup_path`, exits non-zero on `SIGINT`/`SIGTERM` after temp cleanup, and rewrites `Exec=v2ray-rs` to the quoted absolute installed path as a single argument (without `%U` or `sed` interpolation), using `/bin/sh -c "exec \"$@\"" sh <quoted>` when the prefix contains `%`.
- **Catalogs**: `$PREFIX/share/locale` is intentionally left empty because the AppImage bundles its own gettext catalogs.
- **TUN and Anti-DPI privileges**: `install-appimage.sh` never runs `sudo` and does not create the `v2ray-rs` group or `v2ray-rs-bypass` user. An AppImage is mounted `nosuid`, so running **Grant TUN Privileges** in **Preferences -> TUN** relocates both `v2ray-rs-netctl` and `v2ray-rs-antidpi` to `/usr/local/lib/v2ray-rs/` during the same `pkexec` prompt and grants capabilities there. Re-run the grant after updating the AppImage; the app prompts when it detects a stale helper.
- **Run Command with Bypass**: unavailable from an AppImage because `v2ray-rs-run` and the `v2ray-rs-bypass` system user are not bundled.
- **Uninstall**: `--uninstall` removes `bin/v2ray-rs.AppImage` and desktop/icon entries, and leaves any relocated `/usr/local/lib/v2ray-rs/v2ray-rs-netctl` and `/usr/local/lib/v2ray-rs/v2ray-rs-antidpi` untouched with manual cleanup instructions.

Supported environment variables: `V2RAY_RS_INSTALL_DIR`, `V2RAY_RS_VERSION`, `V2RAY_RS_NO_MODIFY_PATH`, and `V2RAY_RS_DOWNLOAD_URL`.

### Arch Linux (AUR)

```bash
yay -S v2ray-rs-bin   # prebuilt from the release tarball
yay -S v2ray-rs       # compiled from source (requires Rust >= 1.100 and protobuf)
```

Both AUR packages ship `v2ray-rs`, `v2ray-rsd`, and `v2ray-rsctl`, plus the system and user systemd units and the `sysusers.d` and `tmpfiles.d` fragments. They do not ship the SysV script. The package hook does not enable or start either unit.

Both packages declare runtime dependencies on `libxcb`, `libxkbcommon`, `libxkbcommon-x11`, `fontconfig`, `ttf-dejavu`, `dbus`, and `libcap` (with `polkit` as an optional dependency) and share `pkg/archlinux/v2ray-rs.install`. During installation, the hook:

1. Creates the `v2ray-rs` group and the `v2ray-rs-bypass` system user.
2. Enforces `root:v2ray-rs` ownership and mode `0750` on `/usr/bin/v2ray-rs-netctl` and `/usr/bin/v2ray-rs-antidpi`, and mode `4750` (setuid) on `/usr/bin/v2ray-rs-run`.
3. Grants `cap_net_admin+ep` to `v2ray-rs-netctl` and `cap_net_admin,cap_net_raw+ep` to `v2ray-rs-antidpi`.
4. Fails closed if any step fails, revoking partial capabilities or setuid bits and resetting helper modes to `0750`.

**Required post-install step**: add your account to the `v2ray-rs` group and log out and back in (or reboot) so TUN mode, Anti-DPI, and *Run Command with Bypass* can execute the group-restricted helpers:

```bash
sudo usermod -aG v2ray-rs "$USER"
```

Disable any enabled unit before removing either package. Removal revokes helper capabilities and resets modes to `0750` while keeping the `v2ray-rs` group and `v2ray-rs-bypass` user intact.

### Debian / Ubuntu (`.deb`)

GitHub Releases publish `v2ray-rs-amd64.deb` and `v2ray-rs-amd64.deb.sha256` built from `pkg/debian/` and `scripts/build-deb.sh` (`make deb`) by repacking the verified release tarball with `dpkg-deb -Zxz --root-owner-group --build`. It targets Debian 12/13 and Ubuntu 24.04/26.04 (`amd64`, glibc `>= 2.36`).

Install via the opt-in installer mode (never invokes `sudo` itself):

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh | sudo sh -s -- --deb
```

Or download `v2ray-rs-amd64.deb` and verify `v2ray-rs-amd64.deb.sha256` directly, then run `sudo apt-get install ./v2ray-rs-amd64.deb`.

What the Debian maintainer scripts (`pkg/debian/{postinst,prerm,postrm}`) do:

1. Prepend `/usr/sbin:/sbin` to `PATH`, create or preserve the `v2ray-rs` group/user and `v2ray-rs-bypass` user (`--home-dir /nonexistent`), and apply/verify `root:v2ray-rs` with `0750` + `cap_net_admin=ep` on `v2ray-rs-netctl`, `0750` + `cap_net_admin=ep cap_net_raw=ep` on `v2ray-rs-antidpi`, and `4750` on `v2ray-rs-run`.
2. Leave services disabled and unstarted and do not create `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `/var/cache/v2ray-rs`, or `/run/v2ray-rs`. `postinst` and `postrm remove` run best-effort `systemctl daemon-reload` only when `/run/systemd/system` exists.
3. On `remove` / `deconfigure`, `prerm` revokes helper capabilities and resets modes to `0750` (treating already-missing non-symlink helpers as absent so broken installs stay removable) while preserving accounts, `/etc/v2ray-rs`, and `/var/lib/v2ray-rs`.
4. On `purge`, `postrm` removes non-symlink `/var/cache/v2ray-rs` and runs best-effort `update-rc.d v2ray-rsd remove` (`dpkg` removes conffile `/etc/init.d/v2ray-rsd`) while retaining `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, and system accounts.

**Required post-install step for TUN/Anti-DPI:** `sudo usermod -aG v2ray-rs "$USER"`, then log out and back in.

**Before `v2ray-rsd import-user-data`:** Debian `dpkg` has no automatic `tmpfiles.d` trigger, so run `sudo systemd-tmpfiles --create` first to provision `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, `/var/cache/v2ray-rs`, and `/run/v2ray-rs`.

**Rollback:** `sudo env V2RAY_RS_VERSION=<prev> sh install.sh --deb` or `sudo apt-get install --allow-downgrades ./v2ray-rs-amd64.deb`. To uninstall, run `sudo apt remove v2ray-rs` (or `sudo apt purge v2ray-rs`).

**Debian 12 software rendering:** On Debian 12 (`bookworm`) hosts without a hardware Vulkan GPU (such as headless X11 or VMs), Mesa 22.3 Lavapipe can render a blank window; launch with `VK_DRIVER_FILES=/dev/null VK_ICD_FILENAMES=/dev/null v2ray-rs` to use GPUI's EGL/GL fallback.

### From Source

Build requirements match the workspace compiler floor in `Cargo.toml` and `rust-toolchain.toml`:

- **Rust `1.100` or newer**: `[workspace.package] rust-version = "1.100"` in `Cargo.toml`; `rust-toolchain.toml` pins `1.100.1` with `clippy` and `rustfmt` (matching CI and Arch packaging).
- **Protocol Buffers compiler**: `protoc` (`protobuf-compiler` on Debian/Ubuntu, `protobuf` on Arch Linux).
- **GPUI build libraries**: `pkgconf` and development headers for `xcb`, `xkbcommon`, `xkbcommon-x11`, and `fontconfig`.

```bash
# Dependencies (Debian/Ubuntu)
sudo apt install build-essential pkgconf libxcb1-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libfontconfig1-dev protobuf-compiler

# Dependencies (Arch)
sudo pacman -S base-devel pkgconf libxcb libxkbcommon libxkbcommon-x11 fontconfig protobuf

# Build and run
git clone https://github.com/victorzhuk/v2ray-rs.git
cd v2ray-rs
cargo build --release
./target/release/v2ray-rs-ui
```

`cargo build --release` builds the GPUI client as `target/release/v2ray-rs-ui`, alongside `v2ray-rsd` and `v2ray-rsctl`. Release packages install the client as `v2ray-rs`.

GTK4/Relm4 remains an optional source build. With the GTK4 and libadwaita development files installed, build it with:

```bash
cargo build --locked --release -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch
```

`make dist` builds the release GPUI tarball and rejects any UI binary that links GTK or libadwaita. Building the full tarball with `make dist` additionally requires `gettext` (`msgfmt` and `msgunfmt`) and the `x86_64-unknown-linux-musl` Rust target (`rustup target add x86_64-unknown-linux-musl`) to build the static helpers (`v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi`).

You also need at least one external proxy backend installed: `v2ray`, `xray` (**25.10.15 or newer** in proxy mode; **26.1.13 or newer** in TUN mode), or `sing-box`.

---

## Usage

1. Launch the app (or `cargo run -p v2ray-rs-ui` from source).
2. The onboarding wizard detects installed backends and guides initial setup.
3. Add a subscription URL or local subscription file - nodes are fetched and parsed automatically.
4. Enable desired nodes, configure routing rules, and click **Connect**.

### Real Delay

Real Delay measures the full proxy path by sending the configured test URL through each tested node. It is distinct from TCP ping and can be used for manual sorting or the Lowest Latency strategy.

Supported backends:

- `sing-box` with Clash API
- `xray` with ObservatoryService
- `v2ray` (`v2fly/v2ray-core`) with ObservatoryService

Privacy details: [`docs/real-delay-privacy.md`](docs/real-delay-privacy.md).

### TUN mode

TUN mode creates a virtual network interface that becomes the system default route, transparently proxying **all** traffic with no per-app configuration. It is available for **sing-box** (self-routes via `auto_route`) and **xray** (uses the external `v2ray-rs-netctl` helper to program the interface address and split routes; requires Xray **26.1.13 or newer**); `v2ray` has no native TUN inbound and does not support TUN mode.

TUN requires `CAP_NET_ADMIN` on the backend binary (`sing-box` or `xray`) and on `v2ray-rs-netctl`. The **Preferences -> TUN -> TUN Mode & Privileges -> Grant TUN Privileges** action runs `setcap` via `pkexec` (applying `cap_net_admin,cap_net_bind_service,cap_net_raw+ep` to the selected backend binary, `cap_net_admin+ep` to `v2ray-rs-netctl`, `cap_net_admin,cap_net_raw+ep` to `v2ray-rs-antidpi`, and mode `4750` to `v2ray-rs-run` where present) and re-checks capabilities before each start.

- **Debian / Ubuntu (`.deb`)**: `pkg/debian/postinst` installs the same helper ownership, modes, and capabilities as Arch while leaving services disabled and unstarted. Join the `v2ray-rs` group (`sudo usermod -aG v2ray-rs "$USER"`) and log out and back in. Run `sudo systemd-tmpfiles --create` before `v2ray-rsd import-user-data` if enabling the system service.
- **Arch Linux**: `v2ray-rs.install` installs `v2ray-rs-netctl` (`cap_net_admin+ep`), `v2ray-rs-antidpi` (`cap_net_admin,cap_net_raw+ep`), and setuid `v2ray-rs-run` (`4750`), all owned by `root:v2ray-rs`. Join the `v2ray-rs` group (`sudo usermod -aG v2ray-rs "$USER"`) and log out and back in; the install hook grants capabilities to the helpers, while **Grant TUN Privileges** in **Preferences -> TUN** grants `CAP_NET_ADMIN` to the selected proxy backend binary if it lacks it.
- **AppImage**: **Grant TUN Privileges** relocates both `v2ray-rs-netctl` and `v2ray-rs-antidpi` to `/usr/local/lib/v2ray-rs/` and grants capabilities there alongside backend binary capabilities.
- **From source**: build the workspace so `v2ray-rs-netctl` and `v2ray-rs-antidpi` sit alongside `v2ray-rs-ui` (or `v2ray-rs`), then run **Grant TUN Privileges** or configure root ownership, group membership, and capabilities on the helpers and backend binary.
- **xray bypass**: **Preferences -> TUN -> Run Command with Bypass** launches a command under the `v2ray-rs-bypass` UID via `v2ray-rs-run` so it exits xray TUN by UID. It is hidden when the `v2ray-rs-bypass` user is absent and is unavailable in AppImages and non-root user installs.

### Anti-DPI

`v2ray-rs-antidpi` runs as an external helper binary (not a Cargo dependency of the UI) using Linux NFQUEUE. Open **Preferences -> Anti-DPI** (`Ctrl+,`):

1. Grant helper capabilities with **Grant TUN Privileges** on **Preferences -> TUN** (covers `v2ray-rs-netctl` and `v2ray-rs-antidpi` in one elevation; **Preferences -> Anti-DPI** shows a capability hint with no inline grant button) and ensure your user is in the `v2ray-rs` group.
2. Enable **Enable Anti-DPI** and set the **NFQUEUE Number** (default `200`).
3. Add individual domains, choose a hostlist file (one domain per line), or use both. A match in either list includes the domain and its subdomains.

See [Anti-DPI setup](docs/antidpi-registry.md#configure-anti-dpi-in-preferences) for strategies, command-line visibility, and helper privileges.

### Configuration

Settings are stored in `~/.config/v2ray-rs/settings.toml`:

```toml
version = 1
socks_port = 1080
http_port = 1081
listen_address = "127.0.0.1"
idle_timeout_secs = 600
ws_heartbeat_secs = 0
tcp_keepalive_secs = 30
auto_resolve_strategy = "last-successful"
auto_update_subscriptions = true
subscription_update_interval_secs = 86400
auto_update_geodata = true
geodata_update_interval_secs = 604800
language = "english"
minimize_to_tray = true
notifications_enabled = true
onboarding_complete = true

[backend]
backend_type = "xray" # "v2ray", "xray", or "singbox"
# binary_path = "/usr/bin/xray"
# config_output_dir = "/tmp/v2ray-rs"

[logging]
backend_level = "warning" # "error", "warning", "info", or "debug"
connection_log = false

[dns]
enabled = true
strategy = "prefer_ipv4" # "prefer_ipv4", "prefer_ipv6", "ipv4_only", or "ipv6_only"

[[dns.servers]]
tag = "remote"
protocol = "doh" # "udp", "tcp", "doh", "dot", "doq", or "h3"
address = "1.1.1.1"
detour = "proxy"

[[dns.servers]]
tag = "domestic"
protocol = "udp"
address = "223.5.5.5"
detour = "direct"

[tun]
enabled = false
interface_name = "tun0"
mtu = 1500
address_v4 = "172.19.0.1/30"
stack = "system" # "system", "gvisor", or "mixed"
strict_route = true
dns_hijack = "hijack" # "hijack", "native", or "disabled"
exclude_routes = []
exclude_processes = []
exclude_domains = []
```

Notes on settings:

- `auto_resolve_strategy` accepts `"list-order"`, `"lowest-latency"`, `"random"`, or `"last-successful"`.
- Omit `backend.binary_path` and `backend.config_output_dir` to use automatic discovery and the default runtime directory.
- Additional sections (`[real_delay]`, `[health_check]`, `[antidpi]`, `[appearance]`, `[dns.fakeip]`, `[[dns.rules]]`, and `[[dns.hosts]]`) can be configured in **Preferences** (`Ctrl+,`) or edited in `settings.toml`.

#### Data layout

All directories follow the XDG Base Directory Specification and can be overridden individually:

- `<config-dir>/settings.toml` - application settings
- `<data-dir>/subscriptions.json` - subscription metadata and node index
- `<data-dir>/subscriptions/` - persisted JSON config-bundle subscription files (`<uuid>.json`, directory `0700`, files `0600`)
- `<data-dir>/routing_rules.json` - routing rules
- `<data-dir>/custom_nodes.json` - manually added nodes
- `<data-dir>/presets/` - saved presets
- `<cache-dir>/geodata/` and `<cache-dir>/geodata-index/` - GeoIP, GeoSite, and sing-box rule-set caches
- `<runtime-dir>/backend.pid`, `<runtime-dir>/generated/`, and `<runtime-dir>/v2ray-rs.lock` - live process state, generated backend configs, and single-instance lock
- `<state-dir>/latency_snapshot.json`, `<state-dir>/logs/`, `<state-dir>/instance.json`, and `<state-dir>/tun_session.v1.json` - persisted state, rotating logs, instance stamp, and TUN recovery journal

### Runtime Profiles

The app supports isolated storage profiles so development, test, and production builds never share data:

| Profile | Qualifier | App ID | Default |
| --- | --- | --- | --- |
| `production` | `v2ray-rs` | `com.github.v2ray-rs` | Release builds |
| `development` | `v2ray-rs-dev` | `com.github.v2ray-rs.dev` | Debug builds |
| `test` | `v2ray-rs-test` | `com.github.v2ray-rs.test` | - |
| `custom:<name>` | `v2ray-rs-<name>` | `com.github.v2ray-rs.<name>` | - |

Resolution order: `--profile` flag > `V2RAY_RS_PROFILE` env > `V2RAY_RS_DEV` env (deprecated) > compile-time default.

Per-directory overrides:

```bash
v2ray-rs --data-dir /tmp/scratch/data --cache-dir /tmp/scratch/cache
```

CLI flags and matching env vars: `--config-dir` (`V2RAY_RS_CONFIG_DIR`), `--data-dir` (`V2RAY_RS_DATA_DIR`), `--cache-dir` (`V2RAY_RS_CACHE_DIR`), `--runtime-dir` (`V2RAY_RS_RUNTIME_DIR`), `--state-dir` (`V2RAY_RS_STATE_DIR`).

To wipe a non-production profile and start fresh:

```bash
v2ray-rs --profile development --reset-instance
```

Production profiles require explicit confirmation:

```bash
v2ray-rs --profile production --reset-instance --i-understand
```

---

## Building & Testing

```bash
cargo check --workspace --all-targets                           # type-check
cargo build --release                                          # build the desktop client, daemon, CLI, and helpers
cargo test --workspace --all-targets -- --test-threads=4        # bounded workspace tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all -- --check                                      # verify formatting
```

Makefile targets: `make build`, `make check-all`, `make clippy` (locked full feature matrix), `make test`, `make test-<crate>`, `make test-installers`, `make test-qualification`, `make lint`, `make dist`, `make deb`. See [CONTRIBUTING.md](CONTRIBUTING.md) for workspace boundaries, compiler floor details, and bounded test practices.

Build the protocol, daemon, and CLI crates with `make build-protocol build-daemon build-cli`. Their focused checks are `make test-protocol test-daemon test-cli`.

`make test-services` checks the service assets. The systemd smoke path requires root, a running systemd, and `V2RAY_RS_SERVICE_SMOKE=1`. For SysV smoke, run `V2RAY_RS_SYSV_SMOKE=1 make test-sysv-init` as an unprivileged user in a disposable container with `start-stop-daemon` and debug daemon and CLI binaries. Before running it, have container root create `/run/v2ray-rs` owned by the test user with mode `0750`, as in the [release workflow](.github/workflows/release.yml).

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) - workspace crates, runtime boundaries, and data layout
- [`docs/antidpi-registry.md`](docs/antidpi-registry.md) - Anti-DPI strategies and setup
- [`docs/RELEASE.md`](docs/RELEASE.md) - release packaging, qualification, and AUR workflow
- [`CONTRIBUTING.md`](CONTRIBUTING.md) - contributor setup, conventions, and verification gates

## License

Apache License 2.0. See [LICENSE](LICENSE).

---

<div align="center">

[v2ray](https://github.com/v2fly/v2ray-core) / [xray](https://github.com/XTLS/Xray-core) / [sing-box](https://github.com/SagerNet/sing-box) / [GPUI Kit](https://github.com/longbridge/gpui-kit) / [Relm4](https://github.com/Relm4/Relm4) / [v2fly GeoIP/GeoSite](https://github.com/v2fly/geoip)

</div>

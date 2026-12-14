<div align="center">

<img src="assets/v2ray-rs.png" width="256" alt="v2ray-rs">

# v2ray-rs

**A modern Linux desktop GUI for v2ray/xray/sing-box proxy management**

[![Rust](https://img.shields.io/badge/rust-1.93.1-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Build Status](https://img.shields.io/github/actions/workflow/status/victorzhuk/v2ray-rs/ci.yml)](https://github.com/victorzhuk/v2ray-rs/actions)

</div>

---

## Features

- **Multi-backend**: v2ray, xray, sing-box — auto-detected from system PATH
- **Subscriptions**: Fetch and parse from URLs or local files (VLESS, VMess, Shadowsocks, Trojan)
- **Routing rules**: GeoIP, GeoSite, domain patterns, IP CIDR with proxy/direct/block actions
- **Process management**: Async lifecycle with crash recovery, graceful shutdown, log capture
- **GPUI desktop UI**: Linux desktop interface with system tray integration
- **XDG compliant**: Full XDG Base Directory layout with runtime profiles and per-directory overrides
- **Real Delay testing**: End-to-end latency probes through each proxy node. Supports sing-box with Clash API and xray/v2ray with ObservatoryService.
- **TUN mode**: System-wide transparent proxying for sing-box and xray via a virtual interface — no per-app setup. One-time `setcap` privilege grant, with automatic route recovery after an unclean shutdown.

---

## Installation

Prebuilt tarballs ship GPUI and require **glibc 2.41 or newer**. The host
provides `libxcb.so.1`, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`,
fontconfig, D-Bus, and a Vulkan loader with a driver or an EGL stack.
Use a native Wayland session or X11, including XWayland.

### Install script

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh | sh
```

Installs under `$HOME/.local` by default:

| Path | Contents |
| --- | --- |
| `bin/` | `v2ray-rs`, `v2ray-rs-netctl`, `v2ray-rs-run` |
| `share/applications/` | desktop entry |
| `share/icons/hicolor/` | app and symbolic icons |
| `share/locale/` | `en_US`, `ru_RU` translations |

The script verifies the download against a checksum baked in when the installer
was published, falling back to the `.sha256` beside the tarball when you pin a
different version or override the URL. If neither digest is available, or the
download does not match it, the installer exits without unpacking anything and
leaves an existing installation untouched. It checks for the GPUI `libxcb`
and `libxkbcommon` libraries before unpacking. Pins to `0.22.1` or older
use the GTK dependency check instead. The script adds `bin/` to `PATH` only
when missing. It appends to `~/.profile`, `~/.bashrc`, and `~/.zshrc` without
creating a `~/.bash_profile` that would shadow `~/.profile`.

It never runs `sudo`. A home-directory install cannot support TUN mode, because
the privileged helpers have to be owned by root; the script says so and points
at the system-wide install or a distribution package (see [TUN mode](#tun-mode)).

```bash
V2RAY_RS_INSTALL_DIR=/usr/local sh install.sh   # different prefix
V2RAY_RS_VERSION=0.22.1 sh install.sh           # pin the last GTK release
V2RAY_RS_NO_MODIFY_PATH=1 sh install.sh         # leave shell rc files alone
sh install.sh --uninstall                       # remove it again
```

### AppImage

Bundles the `libxkbcommon` libraries and gettext catalogs.
The host still provides `libxcb.so.1`, fontconfig, D-Bus, and Vulkan or EGL.

```bash
curl -fsSLO https://github.com/victorzhuk/v2ray-rs/releases/latest/download/v2ray-rs-x86_64.AppImage
chmod +x v2ray-rs-x86_64.AppImage
./v2ray-rs-x86_64.AppImage
```

Or let the installer do it:

```bash
curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install-appimage.sh | sh
```

```bash
sh install-appimage.sh --version v0.22.1   # pin the last GTK release
sh install-appimage.sh --uninstall         # remove it again
sh install-appimage.sh -v                  # verbose
sh install-appimage.sh -q                  # quiet
sh install-appimage.sh --no-modify-path    # leave shell rc files alone
```

It installs under `$HOME/.local` by default, same as the tarball installer:

| Path | Contents |
| --- | --- |
| `bin/v2ray-rs.AppImage` | the image itself, suffix kept so its runtime detects itself |
| `share/applications/` | desktop entry, `Exec=` rewritten to the installed path |
| `share/icons/hicolor/` | app and symbolic icons |
| `env`, `env.fish` | shell snippets adding `bin/` to `PATH` |

The installer warns if `ldconfig` cannot find `libxcb.so.1`. The AppImage
needs an X11 or Wayland session and a host proxy backend. It uses FUSE to
mount. Set `APPIMAGE_EXTRACT_AND_RUN=1` to extract and run without FUSE.

The script never runs `sudo`, and it does not create the `v2ray-rs` group or the
`v2ray-rs-bypass` user, so TUN mode still needs **Grant TUN privileges** in the
TUN preferences plus membership of the `v2ray-rs` group. An AppImage is mounted
`nosuid`, so the route helper cannot hold `cap_net_admin` where it sits — the
grant installs it to `/usr/local/lib/v2ray-rs/` during the same `pkexec` prompt
and grants it there. Re-run the grant after updating the AppImage; the app
prompts when it notices a stale helper.

*Run with bypass* is unavailable from an AppImage: it needs the
`v2ray-rs-bypass` system user and the setuid wrapper, neither of which the
AppImage carries.

### Arch Linux (AUR)

```bash
yay -S v2ray-rs-bin   # prebuilt from the release tarball
yay -S v2ray-rs       # compiled from source
```

Either package installs the privileged helpers and sets their capabilities
through the install hook, so TUN mode works after a single re-login.

### From Source

The default GPUI build needs `protoc`, `pkgconf`, and development files for
XCB, xkbcommon, xkbcommon-x11, and fontconfig.

```bash
# Dependencies (Debian/Ubuntu)
sudo apt install build-essential pkgconf libxcb1-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libfontconfig1-dev protobuf-compiler

# Dependencies (Arch)
sudo pacman -S base-devel pkgconf libxcb libxkbcommon libxkbcommon-x11 fontconfig protobuf

# Build
git clone https://github.com/victorzhuk/v2ray-rs.git
cd v2ray-rs
cargo build --release
```

GTK4/Relm4 remains an optional source build. With the GTK4 and libadwaita
development files installed, build it with
`cargo build --release --no-default-features --features gtk-ui,geodata-fetch`.

`make dist` builds the GPUI tarball and rejects a UI binary that links GTK
or libadwaita. It also needs the `x86_64-unknown-linux-musl` target for the helpers.

You also need at least one proxy backend installed: `v2ray`, `xray`, or `sing-box`.

---

## Usage

1. Launch the app (or `cargo run -p v2ray-rs-ui` from source)
2. The onboarding wizard detects installed backends and guides initial setup
3. Add a subscription URL or local subscription file — nodes are fetched and parsed automatically
4. Enable desired nodes, configure routing rules, click **Connect**

### Real Delay

Real Delay measures the full proxy path by sending the configured test URL through each tested node. It is distinct from TCP ping and can be used for manual sorting or the Lowest Latency strategy.

Supported backends:
- sing-box with Clash API
- xray with ObservatoryService
- v2fly/v2ray-core with ObservatoryService

Privacy details: [`docs/real-delay-privacy.md`](docs/real-delay-privacy.md).

### TUN mode

TUN mode creates a virtual network interface that becomes the system default route, transparently proxying **all** traffic with no per-app configuration. It is available for **sing-box** (self-routes via `auto_route`) and **xray** (a minimal `v2ray-rs-netctl` helper programs the address and split routes); v2ray-core has no native TUN inbound and is excluded.

TUN requires `CAP_NET_ADMIN` on the backend binary. The TUN preferences page offers a one-time **Grant TUN privileges** action (`setcap` via `pkexec`) and re-checks capabilities before each start. The Arch package installs `v2ray-rs-netctl` and grants it `cap_net_admin` via its install hook; from source, build the workspace so the helper sits alongside the UI binary.

### Anti-DPI

Enable it in **Preferences → Anti-DPI**. Add individual domains, choose a
hostlist file, or use both. A match in either list includes the domain and
its subdomains. See [Anti-DPI setup](docs/antidpi-registry.md#configure-anti-dpi-in-preferences)
for filtering, command-line visibility and helper privileges.

### Configuration

Settings are stored in `~/.config/v2ray-rs/settings.toml`:

```toml
version = 1
socks_port = 1080
http_port = 1081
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
backend_type = "xray"
binary_path = "/usr/bin/xray"

[dns]
enabled = false
```

### Runtime Profiles

The app supports isolated storage profiles so development, test, and production builds never share data:

| Profile | Qualifier | App ID | Default |
|---------|-----------|--------|---------|
| `production` | `v2ray-rs` | `com.github.v2ray-rs` | Release builds |
| `development` | `v2ray-rs-dev` | `com.github.v2ray-rs.dev` | Debug builds |
| `test` | `v2ray-rs-test` | `com.github.v2ray-rs.test` | — |
| `custom:<name>` | `v2ray-rs-<name>` | `com.github.v2ray-rs.<name>` | — |

Resolution order: `--profile` flag > `V2RAY_RS_PROFILE` env > `V2RAY_RS_DEV` env (deprecated) > compile-time default.

Per-directory overrides:

```bash
v2ray-rs --data-dir /tmp/scratch/data --cache-dir /tmp/scratch/cache
```

CLI flags and matching env vars: `--config-dir` (`V2RAY_RS_CONFIG_DIR`), `--data-dir`, `--cache-dir`, `--runtime-dir`, `--state-dir`.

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
cargo check --workspace --all-targets       # type-check
cargo build --release         # release build
cargo test --workspace --all-targets        # all tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all               # format
```

Or via Makefile: `make build`, `make test`, `make lint`, `make fmt`.

---

<div align="center">


[v2ray](https://github.com/v2fly/v2ray-core) / [xray](https://github.com/XTLS/Xray-core) / [sing-box](https://github.com/SagerNet/sing-box) / [GPUI Kit](https://github.com/longbridge/gpui-kit) / [Relm4](https://github.com/Relm4/Relm4) / [v2fly GeoIP/GeoSite](https://github.com/v2fly/geoip)

</div>

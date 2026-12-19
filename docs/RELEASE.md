# Releasing

## What a release produces

| Artifact | Built by | Notes |
| --- | --- | --- |
| `v2ray-rs-x86_64-linux.tar.gz` | `tarball` job | GPUI, all three helpers, desktop entry, icons, and translations |
| `v2ray-rs-x86_64-linux.tar.gz.sha256` | `tarball` job | fallback digest when the installer's baked one does not apply |
| `install.sh` | `tarball` job | `scripts/install.sh` with the version and digest substituted |
| `v2ray-rs-x86_64.AppImage` | `appimage` job | GPUI, `v2ray-rs-netctl`, and `v2ray-rs-antidpi` |
| `v2ray-rs-x86_64.AppImage.sha256` | `appimage` job | |
| `install-appimage.sh` | `appimage` job | `scripts/install-appimage.sh` with the version substituted; installs the AppImage into a user prefix |
| `PKGBUILD`, `PKGBUILD-bin` | `release` job | copies of the two Arch recipes with the release SHA-256 digests stamped into `sha256sums` — never `SKIP`; the tracked repo copies keep `SKIP` for the AUR `updpkgsums` flow |
| `v2ray-rs.install` | `release` job | Arch install scriptlet shared by `PKGBUILD` and `PKGBUILD-bin` |

## Linkage

The helpers are static. The GPUI binary links against the system runtime.

| Binary | Target | Linkage |
| --- | --- | --- |
| `v2ray-rs` | `x86_64-unknown-linux-gnu` on `debian:trixie` | Dynamic, glibc 2.41 |
| `v2ray-rs-netctl` | `x86_64-unknown-linux-musl` | static |
| `v2ray-rs-run` | `x86_64-unknown-linux-musl` | static |
| `v2ray-rs-antidpi` | `x86_64-unknown-linux-musl` | static |

Debian 13 (`debian:trixie`) sets the tarball's glibc floor at 2.41. The
`tarball` job uses `objdump` to reject a higher glibc requirement. If the
floor changes, update the `tarball` and `appimage` containers and `GLIBC_MAX`
in `.github/workflows/release.yml`. Record the new floor in the changelog.

The tarball needs `libxcb.so.1`, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`,
fontconfig, D-Bus, and a Vulkan loader with a driver or an EGL stack. The
desktop can use native Wayland or X11, including XWayland.

Release builds use thin LTO, one codegen unit, and `strip = "debuginfo"`. The
last keeps `.symtab`, so a backtrace out of a shipped binary still names
functions.

## Cutting a release

1. Bump the version in **four** places:
   - `Cargo.toml` — `[workspace.package] version`
   - `pkg/archlinux/PKGBUILD` — `pkgver`
   - `pkg/archlinux/bin/PKGBUILD` — `pkgver`
   - `CHANGELOG.md` — new section plus the link refs at the bottom
2. `cargo check` to regenerate `Cargo.lock`.
3. Commit as `chore(release): bump version to X.Y.Z`.
4. `git tag vX.Y.Z && git push --tags`.
   CI's advisory-audit job reads `Cargo.lock` against the RustSec database and
   fails the build whenever a resolved dependency carries a vulnerability
   advisory. A deferred advisory needs a recorded exception naming an owner and
   a review date.

Tag pushes and manual dispatch run the same build and verification jobs.
Publication needs `quality`, `qualification`, `tarball`, `tarball-smoke`,
`appimage`, `appimage-smoke`, and `arch-packages` to pass on the tagged
revision. A dispatch on a branch does not publish.

The `qualification` job reads `docs/qualification/v<version>.json`, the
harness report for the release-candidate matrix, and binds it to the staged
executable: the report revision must be an ancestor of the checked-out
revision with an identical tree outside `docs/qualification` and `openspec`,
all 19 gates must pass with filter `ALL`, and the executable's SHA-256 must
equal the reported candidate digest. A branch dispatch without a report for
its version fails this job, and because publication needs it, `release` and
`aur` are skipped.

The `tarball` job's `Metadata` step checks both Arch `pkgver` fields against
the workspace version. For tag runs it also checks the tag against that
version. A mismatch blocks downstream packaging and publication.

The reusable `ci.yml` workflow has `contents: read` permissions. Its feature
matrix checks the default GPUI build and the optional `gtk-ui,geodata-fetch`
build, then runs headless UI library tests. The test job runs `make test` on
the default build, then runs the optional GTK tests with a 10-minute deadline.
The Arch Clippy and test jobs install `libxcb`, `libxkbcommon`,
`libxkbcommon-x11`, and `fontconfig`. The test job also installs `mesa` and `vulkan-swrast`.

Quality includes required xray, v2ray, and sing-box checks, display-backed tests, and
isolated routing acceptance. Real Delay acceptance drives the production
measurement path against locally installed xray and v2ray serving a loopback
fixture, and checks that a reachable node alone receives a delay while probe
processes and temporary configs exit with the session. Missing required
backends, display, or routing prerequisites fail their jobs. Test commands have
deadlines and worker limits.

Backend and packaging downloads use fixed release asset IDs or a commit-pinned
source URL, and the pinned upstream downloads are verified against a SHA-256
digest before use. Each installer verifies its own payload before extraction.
The `release` job verifies the tarball against its sidecar before stamping
`PKGBUILD-bin`. The tagged source archive remains
the exception: it is hashed after download, and that digest is what the
`release` job stamps into `PKGBUILD`.
Updating a pin requires verifying the new upstream asset and its
digest together. A deleted asset fails the build; it never selects a replacement.
The selected linuxdeploy AppImage includes its AppImage output plugin and
appimagetool, so the same digest covers those bundled tools. The AppImage runtime
is separately pinned and verified, then supplied through `LDAI_RUNTIME_FILE`;
appimagetool must not fetch a replacement runtime during packaging.

The AUR job runs after publication: `updpkgsums` for `v2ray-rs-bin` downloads the
release tarball, which does not exist until `release` has uploaded it.

`make dist` builds the GPUI tarball locally. It rejects GTK or libadwaita
linkage and fails if `readelf -d` cannot inspect the binary. The tarball uses
the local host's glibc. Use it to check layout, not portability.

## Installer verification

Both installers refuse to modify the prefix unless the payload matches a
SHA-256 digest. They prefer the digest baked into the generated installer, then
the `.sha256` published beside the artifact. A missing `sha256sum`, a missing or
malformed sidecar, and a mismatched digest all exit unsuccessfully before
extraction, execution, or any prefix write; `--quiet` does not relax this. An
offline mirror must publish the matching `.sha256` beside the artifact, or the
installer must be regenerated with the artifact digest. `make test-installers`
exercises every failure mode against local fixtures, asserts that an existing
prefix is untouched, and checks that no downloaded payload runs. It also
verifies workspace/PKGBUILD version parity and the checksum stamping the
`release` job applies to the published `PKGBUILD` and `PKGBUILD-bin` assets.

## Verifying a release

Use `readelf -d` to inspect the tarball binaries. The helpers must have no
`NEEDED` entries. A successful `--help` without a display checks CLI startup
and library loading, not rendering. For rendering, use the X11 and Wayland
smoke jobs described below.

Re-running either installer must be idempotent, and `--uninstall` on either one
must leave no files behind under the prefix.

## AppImage payload

The AppImage bundles `v2ray-rs-netctl` and `v2ray-rs-antidpi` (the anti-DPI
engine) but **not** `v2ray-rs-run`. The wrapper
drops to the `v2ray-rs-bypass` system user, which only a distribution package
creates, so a setuid-root copy shipped in an AppImage could not work. Both
helpers are inert where they sit — the squashfs is `nosuid` — and exist only
as the source the privileged grant copies to `/usr/local/lib/v2ray-rs/`.
See the TUN section of `docs/ARCHITECTURE.md`.

The AppImage bundles `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`,
`libxcb-xkb.so.1`, `libXau.so.6`, `libXdmcp.so.6`, and the gettext catalogs.
It relies on the host for `libxcb.so.1`, fontconfig, D-Bus, and the Vulkan
or EGL stack. `install-appimage.sh` warns if `ldconfig` is available and
does not list `libxcb.so.1`.

The image also does not carry FUSE, a desktop session, or a proxy backend. It
needs FUSE to mount, with `APPIMAGE_EXTRACT_AND_RUN=1` as a slower fallback that
extracts and runs in place, an X11 or Wayland session to draw in, and one of
v2ray, xray or sing-box installed on the host.

`install-appimage.sh` installs the image into a user prefix. It extracts the
desktop entry and the icons out of the squashfs and rewrites `Exec=` to the
installed path, because the baked `Exec=v2ray-rs` only resolves when `$PREFIX/bin`
is on `$PATH` and it is not, from a desktop launcher. `$PREFIX/share/locale`
stays empty on purpose: the image carries its own gettext catalogs.

## The AUR packages

`v2ray-rs-bin` unpacks the release tarball; `v2ray-rs` compiles from the source
tarball. `v2ray-rs-bin` declares `provides`/`conflicts` on `v2ray-rs` — the
usual one-sided arrangement for a `-bin` sibling — so only one can be installed.
Both share `pkg/archlinux/v2ray-rs.install`, which creates the `v2ray-rs` group
and `v2ray-rs-bypass` user and applies the helper capabilities.

Both Arch recipes declare `libxcb`, `libxkbcommon`, `libxkbcommon-x11`,
`fontconfig`, `dbus`, and `libcap`. The source recipe honors `RUSTUP_TOOLCHAIN`
and uses `stable` when unset. It uses `gettext` to compile `.mo` catalogs
from the tracked `.po` files.

The Debian metadata in `crates/ui/Cargo.toml` declares `libxcb1`,
`libxkbcommon0`, `libxkbcommon-x11-0`, `libfontconfig1`, `libdbus-1-3`,
`libcap2`, and `libcap2-bin`.

Provisioning starts from group-restricted helpers. The hook verifies that all
three helpers exist, applies `root:v2ray-rs` ownership and mode 0750, verifies
that baseline, then grants `CAP_NET_ADMIN` to netctl, the
`cap_net_admin,cap_net_raw` pair to the anti-DPI helper, and the setuid bit to
run. It verifies the final state — netctl 0750 with `cap_net_admin`, antidpi
0750 with `cap_net_admin,cap_net_raw`, run 4750, all owned by `root:v2ray-rs` —
and on any failure reports the affected helper, removes a partially applied
capability or setuid bit, and leaves TUN and the anti-DPI engine disabled until
an operator repairs permissions. Removal strips the capability but keeps the
`v2ray-rs` group and `v2ray-rs-bypass` user, so a reinstall preserves their
UID, GID, and memberships. `make test-installers` exercises install, upgrade,
induced failure, removal, and reinstall against a temporary helper tree.

An AUR repository is created by the first push to its name, so no manual
registration is needed. The push only fails if someone else already owns
`v2ray-rs-bin`.

## GPUI packaging gates and GTK rollback runbook

- `tarball` builds GPUI on Debian 13 and rejects GTK or libadwaita linkage.
- `appimage` uses pinned `linuxdeploy` and AppImage runtime assets. It checks
  that the bundle excludes GTK and libadwaita, includes the two static helpers,
  excludes `v2ray-rs-run`, and retains the desktop entry, icons, and catalogs.
- `tarball-smoke` on Debian 13 and `appimage-smoke` on Ubuntu 24.04 run
  `scripts/smoke-gpui-package.sh` without GTK. They check `--help` and reject
  graphical startup without a display. X11 and native Wayland each check
  that `Ctrl+,` changes the rendered frame and `SIGTERM` exits cleanly.
  The Wayland check unsets `DISPLAY` to prevent XWayland fallback.
- `arch-packages` builds both recipes on `archlinux:base` without GTK. It
  installs them separately and checks linkage and `--help` for each.

An unsuccessful `readelf -d` fails the linkage gate. These checks do not
qualify hardware performance or accessibility.

`install.sh` checks the GPUI libraries by default. An explicit
`V2RAY_RS_VERSION` pin at or below `0.22.1` selects the GTK4/libadwaita check.

### GTK rollback target

- **Last shipped GTK release:** `v0.22.1` (`https://github.com/victorzhuk/v2ray-rs/releases/tag/v0.22.1`, AUR `v2ray-rs` / `v2ray-rs-bin` `0.22.1-1`).
- **Verified SHA-256 digests (GitHub Release `v0.22.1`):**
  - `v2ray-rs-x86_64-linux.tar.gz`: `82a5f38f8e90e2147b4aaf394ff450d58dc3a76d17d87c65d171c1317b423e3b`
  - `v2ray-rs-x86_64.AppImage`: `3449921c484ace4857a757008f17077f3728b1bec049580996c1813161ee42c0`
  - `install.sh`: `6bdacc3ed27bc73c766eced044e63624fd7419fd5c02ee678fff5b3f5f65d1ba`
  - `install-appimage.sh`: `fa44d354b7dffe57024eb1a75568e9187e175acb2e5043737e62d02743c1dee9`
  - `PKGBUILD`: `f0203f8be8e83472c9ce51e7dfe88c2b259b0ab0821fac8a39d676091c30c414`
  - `PKGBUILD-bin`: `71c6c16bad6d93a7d3462066cdd67f7b8a0db2bf6d1fb219751a9907b8a21348`
  - `v2ray-rs.install`: `e95f566e9fd5434551f50a63603fc2244b03ad7ea8cf108056c3592db4d5fcce`
- **Rollback steps:**
  1. Cleanly stop any active proxy session and verify no pending TUN or anti-DPI recovery journal remains.
  2. Exit `v2ray-rs` so `runtime_dir/v2ray-rs.lock` is released.
  3. Reinstall `v0.22.1` via `V2RAY_RS_VERSION=0.22.1 sh install.sh` (or `install-appimage.sh --version v0.22.1` / Arch package downgrade).
  4. Launch `v2ray-rs` against the existing profile without resetting data; settings, subscriptions, manual nodes, and routing rules remain schema-compatible.

# Releasing

This runbook describes workspace release boundaries, tooling agreement, qualification, packaging, installer validation, and AUR publication for `v2ray-rs`.

---

## Workspace Boundaries, Tooling, and Release Assets

### The Twelve Crates and Runtime Executables

The workspace under `crates/*` contains twelve crates:

- `v2ray-rs-core` (`crates/core`) - domain models, effective DNS and host-override rendering (`config/`), config generation, and XDG atomic persistence (`AppPaths`, `subscription_blobs/`, TUN session journal)
- `v2ray-rs-subscription` (`crates/subscription`) - subscription fetching, parsing, sing-box/Xray JSON import, and Real Delay probe helpers (`core`, `process`)
- `v2ray-rs-process` (`crates/process`) - backend process management, PID files, route/Anti-DPI orchestration, pre-launch TUN DNS pinning, and session supervision (`session/`: `supervisor.rs`, `builders.rs`, `health.rs`, `cleanup.rs`, `backend_warning.rs`)
- `v2ray-rs-netctl` (`crates/netctl`) - privileged route helper binary (`tun-session`; `core` dev-only)
- `v2ray-rs-run` (`crates/run`) - minimal setuid-root bypass wrapper (`libc` only)
- `v2ray-rs-tun-session` (`crates/tun-session`) - shared TUN ownership journal and recovery state machine (leaf crate)
- `v2ray-rs-tray` (`crates/tray`) - StatusNotifierItem system tray (`core`)
- `v2ray-rs-ui` (`crates/ui`) - desktop client, packaged as `v2ray-rs`, with a shared controller, default GPUI frontend, and optional GTK frontend (`core`, `protocol`, `tray`)
- `v2ray-rs-antidpi` (`crates/antidpi`) - NFQUEUE DPI-circumvention library and `v2ray-rs-antidpi` helper binary (`tun-session`)
- `v2ray-rs-protocol` (`crates/protocol`) - daemon wire types and client transport (`core`)
- `v2ray-rs-daemon` (`crates/daemon`) - `v2ray-rsd`, the workspace and backend session owner (`core`, `process`, `subscription`, `protocol`)
- `v2ray-rs-cli` (`crates/cli`) - `v2ray-rsctl`, the command-line daemon client (`core`, `protocol`)

The desktop and CLI communicate with `v2ray-rsd` over a Unix socket, not through a direct Cargo dependency on the daemon. The privileged helpers (`v2ray-rs-antidpi`, `v2ray-rs-netctl`, and `v2ray-rs-run`) and proxy backends (`v2ray`, `xray`, and `sing-box`) run as separate executables.

### Runtime Boundaries and Data Layout

- **Process supervision and pre-launch TUN DNS pinning**: `crates/process/src/session/` (`supervisor.rs`, `builders.rs`, `health.rs`, `cleanup.rs`, `backend_warning.rs`) supervises backend processes, bounds log channels (dropping excess batches rather than growing memory), tracks health and DNS failure windows for optional failover, and enforces fail-closed cleanup (`CleanupPending`, `CleanupRecoveryRequired`, and `EngineDegraded`) for TUN and Anti-DPI helpers. Pre-launch TUN hostname DNS pinning (`pins_enabled`, `resolve_pins`, `pin_hosts_for`, `pin_hosts`, `apply_pins`, `unpinned_host`, `probe_pins`) lives in `crates/process/src/session/{builders,supervisor}.rs` and runs **only** when `settings.tun.enabled && settings.backend.backend_type != BackendType::V2ray` (TUN mode with `xray` or `sing-box`, never proxy-only mode and never `v2ray`), resolving node hostnames via OS lookup, writing `HostOverride` entries into `effective_settings.dns.hosts`, and gating xray TUN `capture_dns`.
- **Effective DNS and host-override rendering**: `crates/core/src/resolve.rs` does not perform DNS pinning (`resolve_via_nodes`, `ConnectionCandidate`, `LatencySnapshot`, `ConnectionPlanner`); `crates/core/src/config/` consumes `settings.dns.hosts` (`HostOverride`), `EffectiveDns`, and `effective_dns_strategy` when emitting generated backend configs (`v2ray`, `xray`, and `sing-box`), protecting reserved server tags (`hosts`, `fakeip`, `sys-dns-bootstrap`, `tun-dns-fallback`) and normalizing sing-box domain suffixes (`normalize_domain_suffix`).
- **`WorkspaceStore`**: `v2ray-rsd` acquires the workspace lock before loading settings, subscriptions, routing rules, and custom nodes. The desktop and CLI use the daemon's socket to read and change workspace state.
- **`subscription_blobs/`**: `AppPaths::subscription_blobs_dir()` resolves to `<data-dir>/subscriptions/` for JSON config-bundle subscription files. User-added local `File` sources outside that directory are not managed bundle files.

### Compiler Floor and Tooling Agreement

All compiler and tooling pins MUST agree across `Cargo.toml`, `rust-toolchain.toml`, CI workflows, Arch packaging, `README.md`, `CONTRIBUTING.md`, and this document:

- **Workspace compiler floor**: `Cargo.toml` sets `edition = "2024"` and `rust-version = "1.100"`, with release profile `lto = "thin"`, `codegen-units = 1`, and `strip = "debuginfo"` (preserving `.symtab` for readable backtraces).
- **Toolchain pin**: `rust-toolchain.toml` pins `1.100.1` with `clippy` and `rustfmt`.
- **CI and packaging**: `.github/workflows/ci.yml` and `.github/workflows/release.yml` (including the `arch-packages` job) pin Rust `1.100.1`. `pkg/archlinux/PKGBUILD` honors `RUSTUP_TOOLCHAIN` (defaulting to `stable` for local `makepkg`), and `pkg/archlinux/bin/PKGBUILD` repacks the prebuilt tarball.
- **Packaging toolchain**: `protobuf-compiler` (`protoc`; `protobuf` on Arch), `gettext` (`msgfmt` and `msgunfmt`), `pkgconf`, XCB/xkbcommon/xkbcommon-x11/fontconfig development files, `dpkg-deb` (for `make deb` / `scripts/build-deb.sh`), and the `x86_64-unknown-linux-musl` Rust target for static helpers. `.github/workflows/release.yml` enforces `GLIBC_MAX=2.36` (`debian:bookworm`, `Swatinem/rust-cache` `prefix-key: v1-bookworm`).

### What a Release Produces

| Artifact | Built by | Notes |
| --- | --- | --- |
| `v2ray-rs-x86_64-linux.tar.gz` | `tarball` job | GPUI `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, three static helpers, five templates under `share/v2ray-rs/services/`, desktop entry, icons, `en_US`/`ru_RU` `.mo` catalogs, and `LICENSE` |
| `v2ray-rs-x86_64-linux.tar.gz.sha256` | `tarball` job | fallback digest when the installer's baked digest does not apply |
| `v2ray-rs-amd64.deb` | `tarball` job | `amd64` Debian/Ubuntu package built by `scripts/build-deb.sh` (`dpkg-deb -Zxz --root-owner-group --build`) from the verified release tarball and `pkg/debian/` |
| `v2ray-rs-amd64.deb.sha256` | `tarball` job | bare-filename SHA-256 sidecar for `v2ray-rs-amd64.deb` |
| `install.sh` | `tarball` job | generated by `scripts/gen-installer.sh` (4 args: version, tarball, `.deb`, output) with `APP_VERSION`, `ARTIFACT_SHA256`, and `DEB_SHA256` substituted |
| `v2ray-rs-x86_64.AppImage` | `appimage` job | GPUI `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-antidpi`, desktop entry, icons, and `en_US`/`ru_RU` `.mo` catalogs. No `v2ray-rs-run`. The AppImage installer does not install host services. |
| `v2ray-rs-x86_64.AppImage.sha256` | `appimage` job | SHA-256 digest of the AppImage |
| `install-appimage.sh` | `appimage` job | generated by `scripts/gen-installer-appimage.sh` from `scripts/install-appimage.sh` with version and SHA-256 substituted |
| `PKGBUILD`, `PKGBUILD-bin` | `release` job | Arch recipes from the tagged commit stamped by `scripts/stamp-release-pkgbuilds.sh` with concrete 64-hex SHA-256 digests (never `SKIP`; tracked repo copies keep `SKIP` for AUR `updpkgsums`) |
| `v2ray-rs.install` | `release` job | Arch install scriptlet (`pkg/archlinux/v2ray-rs.install`) shared by `PKGBUILD` and `PKGBUILD-bin` |

### Linkage and Runtime Requirements

| Binary | Target | Linkage |
| --- | --- | --- |
| `v2ray-rs` | `x86_64-unknown-linux-gnu` on `debian:bookworm` | Dynamic, glibc `<= 2.36`, no GTK4 or libadwaita |
| `v2ray-rsd`, `v2ray-rsctl` | `x86_64-unknown-linux-gnu` on `debian:bookworm` | Dynamic, glibc `<= 2.36`, no GTK4 or libadwaita |
| `v2ray-rs-netctl` | `x86_64-unknown-linux-musl` | Static (zero `NEEDED` entries) |
| `v2ray-rs-run` | `x86_64-unknown-linux-musl` | Static (zero `NEEDED` entries) |
| `v2ray-rs-antidpi` | `x86_64-unknown-linux-musl` | Static (zero `NEEDED` entries) |

The tarball's GNU binaries build on Debian 12 (`debian:bookworm`) with `Swatinem/rust-cache` `prefix-key: v1-bookworm`. The `tarball` job checks `v2ray-rs-ui`, `v2ray-rsd`, and `v2ray-rsctl` with `readelf -d` and `objdump -T`, rejecting GTK/libadwaita linkage or glibc symbols above `GLIBC_MAX=2.36`. If the floor changes, update the `tarball`, `tarball-smoke`, and `appimage` containers and `GLIBC_MAX` in `.github/workflows/release.yml` and record it in `CHANGELOG.md`.

The GPUI binary links neither GTK4 nor libadwaita and requires `libxcb.so.1`, `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libwayland-client0`, `libwayland-cursor0`, fontconfig, D-Bus, and a Vulkan loader with a driver or an EGL stack on X11 or native Wayland (including XWayland).

---

## Cutting a Release

### Documentation Ordering and Qualification Gate

**Create and push an annotated release tag (`git tag -a vX.Y.Z -m "Release vX.Y.Z"`) ONLY AFTER qualification passes on the exact final candidate commit.**

Follow this order strictly:

1. **Pass CI before release documentation lands.** Code and packaging changes MUST pass `.github/workflows/ci.yml` on the release revision before documentation commits land. Documentation may be prepared in advance, but MUST NOT land before CI is green.
2. **Bump version metadata together.** Update:
   - `Cargo.toml` (`[workspace.package] version`)
   - `pkg/archlinux/PKGBUILD` (`pkgver`)
   - `pkg/archlinux/bin/PKGBUILD` (`pkgver`)
   - `CHANGELOG.md` (release section and reference links at the bottom)
3. **Refresh `Cargo.lock` and verify compiler floor parity.** Run `cargo check` to update `Cargo.lock`, and confirm the compiler floor and tooling requirements agree across `Cargo.toml`, `rust-toolchain.toml`, CI workflows, `PKGBUILD`, `bin/PKGBUILD`, `README.md`, `CONTRIBUTING.md`, and `docs/RELEASE.md`.
4. **Run local gates.**

   ```bash
   make fmt
   make clippy
   make check-all
   make test
   make test-installers
   make test-qualification
   cargo audit --file Cargo.lock
   ```
5. **Commit and wait for green CI.** Land the release commit(s) and confirm CI passes on `HEAD`.
6. **Qualify the exact final candidate commit after documentation lands.** Produce `docs/qualification/vX.Y.Z.json` from the release-candidate qualification harness summary (`filter: "ALL"`, `certified: true`, all 19 expected gates passing, candidate `revision`, `candidate.sha256`, and CI run metadata). Note that `scripts/test-qualification.sh` runs negative-fixture self-tests of `scripts/check-qualification.py` in `/var/tmp`, and `scripts/check-qualification.py` is a read-only verifier - neither script generates the qualification report. Verify the committed report against the staged release executable with `python3 scripts/check-qualification.py --report docs/qualification/vX.Y.Z.json --executable <path>`. The verifier requires `revision` to be a full 40-hex commit ID that is an ancestor of `HEAD` with no diff between `revision` and `HEAD` outside `docs/qualification` and `openspec` (`git diff --quiet <revision> HEAD -- . ':(exclude)docs/qualification' ':(exclude)openspec'`), every gate's `revision` matching `revision`, every gate's `candidate_sha256` and the executable's SHA-256 matching `candidate.sha256`, `filter == "ALL"`, `certified == true`, and all 19 expected gates passing. Qualify the exact final candidate commit after release documentation lands so `revision` matches `HEAD` directly; an ancestor `revision` passes only when `HEAD` changes nothing outside `docs/qualification` and `openspec` and fails on any source, workflow, or packaging change. Commit `docs/qualification/vX.Y.Z.json` and confirm CI passes on that commit.
7. **Create and push the annotated tag only after qualification succeeds.**

   ```bash
   git tag -a vX.Y.Z -m "Release vX.Y.Z"
   git push origin vX.Y.Z
   ```

   Pushing the annotated `vX.Y.Z` tag triggers `.github/workflows/release.yml`, which independently re-runs CI, packaging, qualification, installed GUI smoke on X11 and native Wayland, Arch package smoke, GitHub Release publication, and AUR publication.

---

## Release Pipeline (`.github/workflows/release.yml`)

`.github/workflows/release.yml` and `.github/workflows/aur-publish.yml` declare workflow-level `permissions: contents: read`; only the `release` job in `release.yml` grants `permissions: contents: write`. External GitHub Actions across `ci.yml`, `release.yml`, and `aur-publish.yml` are pinned to 40-char commit SHAs with version comments. `GLIBC_MAX` is `2.36`. Both tag pushes (`v*`) and manual dispatch run the build and verification jobs, but `release` and `aur` execute **only** when `startsWith(github.ref, 'refs/tags/')`. A branch dispatch validates packaging and qualification without publishing anything.

The workflow executes the following jobs in dependency order:

1. **`quality`** - calls `.github/workflows/ci.yml` (`permissions: contents: read`):
   - `fmt`: `cargo fmt --check --all`.
   - `clippy` (`archlinux:base`, Rust `1.100.1`): `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, per-feature `--locked` Clippy matrix (`default`, `gtk-ui,geodata-fetch`, `gpui-ui`, `gtk-ui`, `--no-default-features` on `ui` and `core`) + headless UI library tests, and `--locked` compile-gated `--features privileged-tests`.
   - `test` (`archlinux:base`, Rust `1.100.1`): pinned `sing-box`, `xray`, `v2ray`, and geodata. Runs `make test-installers test-services`, bounded non-root builder tests (`make test CARGO_FLAGS="--locked -j 2 --no-fail-fast" TEST_TIMEOUT=10m TEST_THREADS=2`), and bounded GTK tests (`timeout 10m cargo test ... -- --test-threads=2`).
   - `routing-acceptance` (`ubuntu-latest`): installs `protobuf-compiler`, `iproute2`, `nftables`, `ethtool`, `openssl`, `jq`, `shellcheck`, `dash`, and pinned `sing-box`, then runs isolated network-namespace tests for `singbox_routing`, `v2ray-rs-antidpi`, `v2ray-rs-netctl`, `scripts/test-arch-hook-namespace.sh`, `dash -n` + `shellcheck` on `pkg/debian/{postinst,prerm,postrm}` (plus `shellcheck scripts/build-deb.sh`), `V2RAY_RS_REQUIRE_NETNS=1 scripts/test-deb-hook-namespace.sh`, and a fixture `scripts/build-deb.sh` check (`dpkg-deb -I`, `dpkg-deb -c`, `DEBIAN/md5sums`, and `ar t` `control.tar.xz`/`data.tar.xz`).
   - `audit`: runs pinned `cargo-audit` (`v0.22.2`) with `cargo audit --file Cargo.lock` against the RustSec advisory database and fails the build on any vulnerability. Deferred advisories require a documented exception with an owner and review date.
2. **`helpers`** (no `needs`) - builds static musl helpers (`v2ray-rs-netctl`, `v2ray-rs-run`, `v2ray-rs-antidpi`) on Rust `1.100.1` (`x86_64-unknown-linux-musl`) and verifies with `readelf -d` that none contain dynamic `NEEDED` entries.
3. **`tarball`** (`needs: helpers`, `debian:bookworm`, Rust `1.100.1`, `Swatinem/rust-cache` `prefix-key: v1-bookworm`):
   - Builds GPUI `v2ray-rs-ui`, `v2ray-rsd`, and `v2ray-rsctl`. Checks all three binaries for unwanted GTK/libadwaita linkage (`readelf -d`) and glibc symbols above `GLIBC_MAX=2.36` (`objdump -T`).
   - Runs `scripts/check-pkgbuild-version.sh` to verify both `pkg/archlinux/PKGBUILD` and `pkg/archlinux/bin/PKGBUILD` `pkgver` values match the workspace version (and the pushed tag on tag runs).
   - Runs `scripts/stage-dist.sh` with `--daemon` and `--cli` to stage the tarball inventory above. Catalog compilation and verification require `msgfmt` and `msgunfmt` from `gettext`.
   - Builds `v2ray-rs-amd64.deb` and `v2ray-rs-amd64.deb.sha256` with `scripts/build-deb.sh` and uploads them as the `deb` artifact.
   - Generates `install.sh` via 4-arg `scripts/gen-installer.sh` baking `APP_VERSION`, `ARTIFACT_SHA256`, and `DEB_SHA256`.
4. **`qualification`** (`needs: tarball`, `fetch-depth: 0`, runs in parallel with `tarball-smoke` and `deb-smoke`): rehearses negative-fixture rejection cases with `scripts/test-qualification.sh` ("Rehearse rejected reports"), then runs `python3 scripts/check-qualification.py --report docs/qualification/v${version}.json --executable ...` ("Check the qualification report for this revision"). Verifies that `docs/qualification/v${version}.json` exists, binds to the staged executable SHA-256, passes all 19 expected gates with `filter: "ALL"` and `certified: true`, and matches the tagged revision (ancestor with identical tree outside `docs/qualification` and `openspec`).
5. **`tarball-smoke`** (`needs: tarball`, `debian:bookworm`): installs the tarball into an isolated prefix with the uploaded `install.sh`. Runs the opted-in SysV lifecycle test as an unprivileged user with a dedicated `/run/v2ray-rs`. Runs GUI smoke on X11 and native Wayland with `ru_RU.UTF-8` and the installed `--ctl` binary (`scripts/smoke-gpui-package.sh` detects Weston 10 vs 11+ CLI flags) with `VK_DRIVER_FILES=/dev/null VK_ICD_FILENAMES=/dev/null` so GPUI uses Mesa 22.3.6 EGL/GL `llvmpipe` instead of Lavapipe's blank uncomposited Xvfb output. Both legs require headless exit `1`, nonblank rendering, a visible Preferences transition, a translated label, and clean shutdown. XWayland fallback fails the Wayland leg.
6. **`deb-smoke`** (`needs: tarball`, `fail-fast: false`, matrix `debian:bookworm`, `debian:trixie`, `ubuntu:24.04`, `ubuntu:26.04`): downloads `tarball` and `deb`, asserts baked `DEB_SHA256` matches `v2ray-rs-amd64.deb.sha256`, installs only `curl` and `ca-certificates` before the `.deb`, verifies non-root `install.sh --deb` rejection, installs via uploaded `install.sh --deb` from `file://`, verifies `--help`, `dpkg -s`/`-L`/`--verify`, conffile `/etc/init.d/v2ray-rsd`, linkage, helper privileges, disabled services, `--reinstall` capability restoration, explicit downgrade (`0.0.1` fixture `.deb`) and upgrade with sentinels intact, SysV lifecycle smoke (unprivileged smoke user in group `v2ray-rs`), X11 + native Wayland GPUI smoke (`ru_RU.UTF-8`; `debian:bookworm` uses the same `VK_DRIVER_FILES=/dev/null VK_ICD_FILENAMES=/dev/null` EGL/GL `llvmpipe` fallback while `debian:trixie`, `ubuntu:24.04`, and `ubuntu:26.04` remain on Lavapipe Vulkan), `apt-get remove` (`Privilege cleanup verified`, helpers gone, conffile/sentinels/accounts retained), and `apt-get purge` (`/var/cache/v2ray-rs` and `/etc/init.d/v2ray-rsd` removed, `/etc/v2ray-rs`, `/var/lib/v2ray-rs/data`, and accounts retained).
7. **`appimage`** (`needs: tarball`, `debian:bookworm`, `libfuse2`): stages `AppDir/usr` from the tarball, removes `v2ray-rs-run` and the top-level `LICENSE` and `README.md`, and checks that the daemon and CLI remain executable. Builds the AppImage with pinned `linuxdeploy` and `LDAI_RUNTIME_FILE` and generates `install-appimage.sh`.
8. **`appimage-smoke`** (`needs: appimage`, `ubuntu:24.04`): verifies `--help` and extracted contents, including both headless binaries. Installs the AppImage in a user prefix, checks `Exec=` encoding, and runs X11 and native Wayland smoke with the extracted `--ctl` binary and `ru_RU.UTF-8`.
9. **`arch-packages`** (`needs: tarball`, `archlinux:base`): builds and installs `v2ray-rs` and `v2ray-rs-bin` separately, checks source-recipe linkage, and runs bounded X11 smoke with `/usr/bin/v2ray-rs` and `--ctl /usr/bin/v2ray-rsctl` for each.
10. **`services`** (`needs: tarball`, `ubuntu-latest`): verifies the tarball checksum, extracts the payload, and runs `scripts/test-services.sh --root` as root with `V2RAY_RS_SERVICE_SMOKE=1`.
11. **`release`** (`needs: [quality, qualification, tarball, tarball-smoke, deb-smoke, appimage, appimage-smoke, arch-packages, services]`, tags only): downloads `tarball`, `deb`, and `appimage` artifacts, collects and stamps both Arch recipes, then publishes release assets and `v2ray-rs.install` via `softprops/action-gh-release@v2`.
12. **`aur`** (`needs: release`, tags only): invokes `./.github/workflows/aur-publish.yml` with `secrets: inherit`.

Tooling and backend downloads in CI and packaging (`sing-box`, `xray`, `v2ray`, geodata, `cargo-audit`, `linuxdeploy` with bundled `appimagetool`/plugin, and the AppImage runtime via `LDAI_RUNTIME_FILE`) use fixed release asset IDs or commit-pinned URLs verified against pinned SHA-256 digests; a deleted or mismatched asset fails the build rather than selecting a replacement. The tagged source archive downloaded during `PKGBUILD` checksum stamping is the exception: it is downloaded from GitHub's tag archive URL and hashed after download, and that SHA-256 digest is what `release` stamps into `PKGBUILD`.

---

## PKGBUILD Validation and Checksum Stamping

- **Pre-tag version check (`scripts/check-pkgbuild-version.sh`)**: takes `[--print-version] [repo-root]` and validates `pkg/archlinux/PKGBUILD` and `pkg/archlinux/bin/PKGBUILD` against `Cargo.toml` (with each recipe path handled as one argument). Any mismatch blocks packaging and publication.
- **Release asset stamping (`scripts/stamp-release-pkgbuilds.sh`)**: runs in the `release` job before uploading `PKGBUILD` and `PKGBUILD-bin`. It captures `sha256sum -b` exit status before parsing output, stages both rewritten recipes inside the assets directory with mode `0644`, validates both complete staged recipes and their 64-hex SHA-256 digests before replacing either destination recipe, avoids word-splitting temp paths, and fails closed without replacing either recipe if any check fails. Uploaded assets contain concrete SHA-256 digests (tagged source archive digest in `PKGBUILD`, verified Linux tarball digest in `PKGBUILD-bin`), never `SKIP`.

---

## AUR Publication (`.github/workflows/aur-publish.yml`)

AUR publication is strictly callable-only:

- `.github/workflows/aur-publish.yml` declares **only** `on: workflow_call`. It has **no** standalone `workflow_dispatch`.
- Standalone dispatch SHALL NOT publish to AUR, and publication CANNOT bypass qualification, installed package smoke, Arch package smoke, or `release`. The `aur` job runs only after `release` succeeds for the same tagged revision and artifacts.
- The workflow publishes the matrix (`v2ray-rs` and `v2ray-rs-bin`) using `KSXGitHub/github-actions-deploy-aur@v4.1.3` with `assets: pkg/archlinux/v2ray-rs.install`, `updpkgsums: true`, and `post_process: rm -f ./*.tar.gz`.
- `updpkgsums: true` runs after `release` uploads the tarball, and the tracked recipes under `pkg/archlinux/` keep `sha256sums=('SKIP')` while release asset copies are stamped with concrete SHA-256 digests. No manual `pkgrel` bump is needed for a new upstream version.
- If an AUR push fails transiently, re-run the failed `aur` job (or failed job chain) **within the original tag-triggered release workflow run** in GitHub Actions. Never bypass qualification or dispatch AUR publication standalone. An AUR repository is created on the first push to its name unless another maintainer already owns `v2ray-rs-bin`.

---

## Installer Verification Contract

Both generated installers fail closed before modifying the install prefix:

- **`install.sh` (`scripts/install.sh`)**:
  - Rejects empty, relative, newline-containing, or `..`-segment `V2RAY_RS_INSTALL_DIR` values, strips trailing slashes, resolves symlinked ancestors in `is_nosuid`, escapes shell/fish metacharacters when writing `env`, `env.fish`, and rc source lines, and exits `130`/`143` on `SIGINT`/`SIGTERM` after cleaning up temp files.
  - Normalizes explicit versions (`V2RAY_RS_VERSION`), accepting an optional leading `v`.
  - Verifies the downloaded archive against its baked SHA-256 digest, falling back to the `.sha256` beside the artifact when overriding version or `V2RAY_RS_DOWNLOAD_URL`. Missing `sha256sum`, missing or malformed `.sha256`, or digest mismatch exits before extraction or prefix writes (`--quiet` does not relax this).
  - Validates the payload before writing to the prefix. Stable releases through `0.23.1` do not require the service payload. Later releases require `bin/v2ray-rsd`, `bin/v2ray-rsctl`, and all five templates under `share/v2ray-rs/services/`. The `v2ray-rs-antidpi` cutoff remains `0.21.0`. Validation also covers the desktop entry, icons, catalogs, and license, rejecting missing, symlinked, empty, or unreadable inputs.
  - Runs payload-specific runtime checks without requiring development metadata: checks `libxcb.so.1`, `libxkbcommon.so.0`, and `libxkbcommon-x11.so.0` for GPUI releases newer than `0.22.1`, and accepts historical GTK payloads (`<= 0.22.1`) on hosts with GTK4 (`>= 4.18`) / libadwaita (`>= 1.7`) runtime libraries.
  - Root installs under `/usr` or `/usr/local` render both systemd units and the `sysusers.d` and `tmpfiles.d` fragments under `<prefix>/lib`. They also render `/etc/init.d/v2ray-rsd` if `/etc/init.d` exists. Non-root installs render the user unit only with `V2RAY_RS_INSTALL_USER_UNIT=1`, and keep a differing existing unit. Prefixes whose `bin` path contains characters outside `[A-Za-z0-9._+@:/-]` retain templates without rendering.
  - Does not call `systemctl`, `update-rc.d`, or `systemd-sysusers`. Installing files does not enable or start a service or migrate data.
  - `--deb` / `V2RAY_RS_INSTALL_METHOD=deb` runs as root only (never calls `sudo`), defers `PREFIX` expansion and skips `validate_prefix` (safe when `HOME` is unset under `set -u`), accepts `--no-modify-path` / `V2RAY_RS_NO_MODIFY_PATH` as no-ops, rejects `--uninstall`, explicit `V2RAY_RS_INSTALL_DIR`, `V2RAY_RS_INSTALL_USER_UNIT` other than unset/empty/`0`, conflicting `V2RAY_RS_INSTALL_METHOD=tarball` + `--deb`, unknown `V2RAY_RS_INSTALL_METHOD`, and non-apt hosts; verifies `v2ray-rs-amd64.deb` against `DEB_SHA256` or `v2ray-rs-amd64.deb.sha256` before `apt-get`; canonicalizes `_tmp_dir` with `0755` dir / `0644` file modes for `_apt`; passes `--reinstall` on equal version and `--allow-downgrades` only when `V2RAY_RS_VERSION` or `V2RAY_RS_DOWNLOAD_URL` is explicitly set; falls back once to `apt-get update && apt-get install` only when `dpkg-query` does not report `half-configured` or `unpacked`; and warns if `v2ray-rs`/`v2ray-rsd`/`v2ray-rsctl` outside `/usr/bin` shadows `/usr/bin` on `PATH`.
  - `--uninstall` removes rendered integrations only if they match a fresh render of the installed templates. Stop and disable any enabled service before uninstalling. Relocated privileged helpers and backend capabilities remain in place.
- **`install-appimage.sh` (`scripts/install-appimage.sh`)**:
  - Rejects empty, relative, newline-containing, or `..`-segment `V2RAY_RS_INSTALL_DIR` values, strips trailing slashes, escapes shell/fish metacharacters when writing `env`, `env.fish`, and rc source lines, and exits `130`/`143` on `SIGINT`/`SIGTERM` after cleaning up temp files.
  - Normalizes `--version <TAG>` and `V2RAY_RS_VERSION` (accepting an optional leading `v`) and verifies the AppImage against its SHA-256 digest.
  - Extracts the desktop entry and icons from the verified squashfs via `--appimage-extract` and runs an AppImage self-check (`--help`, falling back to `APPIMAGE_EXTRACT_AND_RUN=1`) **before** prefix writes. Failed checks remove only the staging download and leave any existing installation untouched.
  - Rewrites `Exec=v2ray-rs` to the quoted absolute installed path as a single argument (without `%U` or `sed` interpolation), using `/bin/sh -c "exec \"$@\"" sh <quoted>` when the prefix contains `%`, preserving spaces, shell metacharacters, and literal `%` characters through GLib desktop launch.
  - Installs optional `LICENSE` from a local checkout to `<prefix>/share/licenses/v2ray-rs/LICENSE` (skipping piped `curl | sh` runs so an unrelated CWD `LICENSE` is never copied) and intentionally skips `share/locale` because the AppImage bundles its own gettext catalogs.
  - `--uninstall` removes `bin/v2ray-rs.AppImage` and desktop/icon entries while leaving any relocated `/usr/local/lib/v2ray-rs/v2ray-rs-netctl` and `/usr/local/lib/v2ray-rs/v2ray-rs-antidpi` untouched.

`make test-installers` runs `scripts/test-installers.sh`, `scripts/test-arch-hook.sh`, `scripts/test-arch-hook-namespace.sh`, `scripts/test-deb-hooks.sh`, and `scripts/test-deb-hook-namespace.sh` to exercise checksum failures, damaged archives, historical GTK hosts, spaces/`%` prefixes, `install.sh --deb`, `scripts/build-deb.sh`, Arch and Debian hook failure rollback, shared helper parity, and workspace/PKGBUILD parity against local fixtures.

---

## Local Build and Verification Commands

`make dist` builds the GPUI desktop, daemon, CLI, and three static musl helpers, then stages the tarball with `scripts/stage-dist.sh`. `make deb` depends on `dist` and invokes `scripts/build-deb.sh` (requires `dpkg-deb`) to repack the verified tarball into `dist/v2ray-rs-amd64.deb` and bare-filename `dist/v2ray-rs-amd64.deb.sha256`. It rejects GTK/libadwaita linkage in the desktop, daemon, and CLI binaries and requires `msgfmt` and `msgunfmt` from `gettext`. Use the local tarball to inspect layout and run smoke tests, not to verify glibc portability.

```bash
make dist                                    # builds dist/v2ray-rs-x86_64-linux.tar.gz + .sha256
make deb                                     # builds dist/v2ray-rs-amd64.deb + .sha256 (depends on dist)
make build-protocol build-daemon build-cli    # per-crate release builds
make test-protocol test-daemon test-cli       # bounded per-crate tests
make test-services                           # static service asset checks by default
make test-installers                         # runs installer + Arch/Debian hook + namespace hook tests
make test-qualification                      # runs qualification gate tests
scripts/check-pkgbuild-version.sh            # validates PKGBUILD & bin/PKGBUILD versions
scripts/stamp-release-pkgbuilds.sh           # validates & stamps release PKGBUILD digests
dbus-run-session -- bash scripts/smoke-gpui-package.sh \
  --bin "$prefix/bin/v2ray-rs" --ctl "$prefix/bin/v2ray-rsctl" \
  --backend x11 --locale ru_RU.UTF-8
```

Use `readelf -d` to inspect binaries from the tarball or Arch packages: the static helpers must have no `NEEDED` entries and `v2ray-rs` must link neither GTK4 nor libadwaita. A headless `--help` check verifies CLI startup and library loading, not rendering; use `scripts/smoke-gpui-package.sh` on X11 and native Wayland to verify rendered frames, Preferences navigation (`Ctrl+,`), translated labels, and clean `SIGTERM` exit.

Use a temporary prefix for installer checks and dedicated virtual displays for GUI smoke. Pass the CLI from the same package with `--ctl` so the smoke script can stop its isolated daemons. Repeat with `--backend wayland` for native Wayland.

- **systemd:** Run `sudo env V2RAY_RS_SERVICE_SMOKE=1 scripts/test-services.sh --root "$extracted"` only in a clean, disposable VM running systemd. The extracted tarball supplies the binaries and templates. Tier A checks assets. Tier B writes to system paths and starts the service. Require Tier B to run, not skip.
- **SysV:** In a disposable Debian container with `start-stop-daemon`, create an empty `/run/v2ray-rs` at mode `0750`, owned by the unprivileged smoke user. When group `v2ray-rs` already exists in the container (for example, after package install), the smoke user must belong to group `v2ray-rs` (or set `V2RAY_RS_PEER_GROUP`) so `v2ray-rsd --system` can group-own `/run/v2ray-rs/v2ray-rsd.sock`. As that user, run `V2RAY_RS_SYSV_SMOKE=1 make test-sysv-init` with both debug binaries already built. To use packaged binaries, run `V2RAY_RS_SYSV_SMOKE=1 scripts/test-sysv-init.sh --daemon "$prefix/bin/v2ray-rsd" --ctl "$prefix/bin/v2ray-rsctl"` instead. Exit `77` from the script means skipped, not passed.

---

## AppImage Payload

The AppImage bundles `v2ray-rs-netctl` and `v2ray-rs-antidpi` (the Anti-DPI engine) but **not** `v2ray-rs-run`. The wrapper drops privileges to the `v2ray-rs-bypass` system user, which only a distribution package creates, so shipping a setuid-root `v2ray-rs-run` inside an AppImage cannot work. Both helpers sit inert inside the `nosuid` squashfs and act as the source copied to `/usr/local/lib/v2ray-rs/` when the user runs **Grant TUN Privileges**.

The AppImage bundles `libxkbcommon.so.0`, `libxkbcommon-x11.so.0`, `libxcb-xkb.so.1`, `libXau.so.6`, `libXdmcp.so.6`, and the gettext catalogs. It relies on the host for `libxcb.so.1`, fontconfig, D-Bus, and Vulkan or EGL, as well as an X11 or Wayland session, a proxy backend (`v2ray`, `xray`, or `sing-box`), and FUSE (or `APPIMAGE_EXTRACT_AND_RUN=1`).

---

## The Arch Packages, `v2ray-rs.install`, and Debian Packaging (`pkg/debian/`)

Both Arch packages install `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, the privileged helpers, and four service files: the system and user systemd units and the `sysusers.d` and `tmpfiles.d` fragments. Debian packaging (`pkg/debian/` and `scripts/build-deb.sh`, replacing the removed `[package.metadata.deb]` section in `crates/ui/Cargo.toml`) repacks the release tarball into `v2ray-rs-amd64.deb` with the same binaries and four service files, plus conffile `/etc/init.d/v2ray-rsd`. Arch does not ship the SysV script. The tarball keeps all five service templates under `share/v2ray-rs/services/`.

`v2ray-rs-bin` unpacks the release tarball; `v2ray-rs` compiles from the source tarball (using Rust `1.100.1` when built via CI or the pinned toolchain). `v2ray-rs-bin` declares `provides`/`conflicts` on `v2ray-rs` so only one can be installed at a time.

Both Arch recipes declare runtime dependencies on `libxcb`, `libxkbcommon`, `libxkbcommon-x11`, `fontconfig`, `ttf-dejavu`, `dbus`, and `libcap` (with `polkit` optional; the source recipe also declares build dependencies and `gettext` to compile `.mo` catalogs from the tracked `.po` files). `pkg/debian/control.in` declares `libc6 (>= 2.36)`, `libgcc-s1`, `libxcb1`, `libxkbcommon0`, `libxkbcommon-x11-0`, `libwayland-client0`, `libwayland-cursor0`, `libfontconfig1`, `fonts-dejavu-core`, `libdbus-1-3`, `libcap2`, `libcap2-bin`, and `passwd` in `Depends`, plus `libvulkan1 | libegl1, mesa-vulkan-drivers | libgl1-mesa-dri, pkexec | policykit-1` in `Recommends`.

The Debian maintainer hooks (`pkg/debian/{postinst,prerm,postrm}`) are POSIX `/bin/sh` (`# shellcheck shell=dash`) scripts that prepend `/usr/sbin:/sbin` to `PATH`, handle `dpkg` rollback actions (`abort-upgrade`, `abort-remove`, `abort-deconfigure`), fail closed on privilege errors (accepting `root:v2ray-rs` or `root:root` at `0750` with verified absent caps and treating already-missing non-symlink helpers as absent on `prerm remove|deconfigure`), leave system FHS directories uncreated (run `sudo systemd-tmpfiles --create` before `v2ray-rsd import-user-data`), run best-effort `systemctl daemon-reload` only when `/run/systemd/system` exists (in Debian hooks only), remove only non-symlink `/var/cache/v2ray-rs` plus best-effort `update-rc.d v2ray-rsd remove` on `purge`, and retain `/etc/v2ray-rs`, `/var/lib/v2ray-rs`, and system accounts. To roll back a `.deb`, run `sudo env V2RAY_RS_VERSION=<prev> sh install.sh --deb` or `sudo apt-get install --allow-downgrades ./v2ray-rs-amd64.deb`.

Both Arch recipes share `pkg/archlinux/v2ray-rs.install`. Provisioning starts from group-restricted helpers:

1. Creates the `v2ray-rs` group (`groupadd --system`) and `v2ray-rs-bypass` system user (`useradd --system`).
2. Verifies all three helpers exist, applies `root:v2ray-rs` ownership and mode `0750`, verifies that baseline, then grants `cap_net_admin+ep` to `v2ray-rs-netctl`, `cap_net_admin,cap_net_raw+ep` to `v2ray-rs-antidpi`, and mode `4750` (setuid) to `v2ray-rs-run`.
3. Verifies the final state (`v2ray-rs-netctl` `0750` with `cap_net_admin`, `v2ray-rs-antidpi` `0750` with `cap_net_admin,cap_net_raw`, `v2ray-rs-run` `4750`, all owned by `root:v2ray-rs`). On any failure, it reports the affected helper, revokes partially applied capabilities or setuid bits, and resets `0750`.
4. Removal (`pre_remove`) strips capabilities and setuid bits, resets `0750`, and preserves the `v2ray-rs` group and `v2ray-rs-bypass` user so reinstalling preserves UID, GID, and memberships.

Users must be in the `v2ray-rs` group (`sudo usermod -aG v2ray-rs "$USER"`) and log out and back in to run TUN mode, Anti-DPI, and *Run Command with Bypass*.

The Arch hook prints service and removal guidance. It does not call `systemctl`. Package installation does not opt a fresh install into running the daemon. Do not add `NoNewPrivileges` or a directive that implies it to either unit. The privileged helpers depend on file capabilities or setuid.

### Service opt-in, upgrades, and rollback

1. Stop the desktop and any running daemon cleanly before replacing the package. Confirm proxy shutdown and TUN cleanup. Back up the configuration, data, and state of each workspace involved.
2. Before the first system start, provision the `v2ray-rs` account and directories. On systemd, use `sudo systemd-sysusers` and `sudo systemd-tmpfiles --create`. On a SysV-only host, provision the account and directories from the packaged fragments before importing. A fresh SysV `start` can provision them when no import is needed.
3. If moving an existing user workspace to the system daemon, run the import with the source and target stopped. Replace the paths if the source uses XDG overrides. Pass `--source-runtime` with the actual source runtime directory if it is not inferred correctly. Do not re-import an existing system workspace during a regular package upgrade.

   ```bash
   sudo v2ray-rsd import-user-data \
     --source-config "$HOME/.config/v2ray-rs" \
     --source-data "$HOME/.local/share/v2ray-rs" \
     --source-state "$HOME/.local/state/v2ray-rs"
   ```

4. Choose one service manager. For system systemd, run `sudo systemctl daemon-reload` and `sudo systemctl enable --now v2ray-rsd.service`. For a user workspace, use `systemctl --user daemon-reload` and `systemctl --user enable --now v2ray-rsd.service` without a system import. For SysV, start with `sudo /etc/init.d/v2ray-rsd start`. Check the system daemon explicitly with `v2ray-rsctl --socket /run/v2ray-rs/v2ray-rsd.sock status`.
5. Before rolling back to a release without services, run `sudo systemctl disable --now v2ray-rsd.service` for a system unit or `systemctl --user disable --now v2ray-rsd.service` for a user unit. On SysV, run `sudo /etc/init.d/v2ray-rsd stop` and remove any boot registration before removing the script. When downgrading an installer-managed prefix, use the newer installer's `--uninstall` first to remove the matching rendered files and binaries. Resume from the original user profile or its backup, not the imported system copy. Preserve the system workspace for recovery.

Before tagging, rehearse upgrade and rollback with the actual candidate and rollback artifacts in a disposable environment. Use copies of profile data and separate install prefixes. Verify that settings, subscriptions, manual nodes, and routing rules survive and that the rolled-back install does not leave a service or daemon running.

---

## Post-Release Verification

After `.github/workflows/release.yml` finishes:

1. Verify all GitHub Release assets are published: `v2ray-rs-x86_64-linux.tar.gz`, `.sha256`, `v2ray-rs-amd64.deb`, `.sha256`, `install.sh`, `v2ray-rs-x86_64.AppImage`, `.sha256`, `install-appimage.sh`, `PKGBUILD`, `PKGBUILD-bin`, and `v2ray-rs.install`.
2. Verify `PKGBUILD` and `PKGBUILD-bin` assets carry concrete 64-hex SHA-256 digests (not `SKIP`).
3. Verify both AUR packages (`v2ray-rs` and `v2ray-rs-bin`) publish the tagged `pkgver` with `v2ray-rs.install`.
4. Verify upgrade from the previous release and rollback (see below) work cleanly against published artifacts.

---

## GPUI Packaging Gates and GTK Rollback Runbook

- `tarball` builds GPUI, daemon, and CLI on Debian 12 (`debian:bookworm`, `prefix-key: v1-bookworm`, `GLIBC_MAX=2.36`), rejects GTK or libadwaita linkage across all three binaries, and builds `v2ray-rs-amd64.deb` + `.sha256`.
- `appimage` builds on Debian 12 (`libfuse2`) with pinned `linuxdeploy` and AppImage runtime assets. It verifies the bundle excludes GTK and libadwaita, includes `v2ray-rs-netctl` and `v2ray-rs-antidpi`, excludes `v2ray-rs-run`, and retains the desktop entry, icons, and catalogs.
- `tarball-smoke` on Debian 12, `deb-smoke` across `debian:bookworm`, `debian:trixie`, `ubuntu:24.04`, and `ubuntu:26.04`, and `appimage-smoke` on Ubuntu 24.04 install each package via its generated installer and run `scripts/smoke-gpui-package.sh` without GTK on X11 and native Wayland (`ru_RU.UTF-8`). The Wayland check unsets `DISPLAY` to prevent XWayland fallback.
- `arch-packages` builds and installs both recipes on `archlinux:base` without GTK and runs bounded X11 GUI smoke on `/usr/bin/v2ray-rs`.

### First published GPUI release

- **Version:** `v0.23.0` (`https://github.com/victorzhuk/v2ray-rs/releases/tag/v0.23.0`, tagged commit `ab51925d021f2d0faa650cfe032e78c3d12f3f84`, annotated tag object `02a24b147e0d510a7f15434915f27285ab99ff5e`, Release run `51820895420`, published `2026-12-25T17:35:18Z`, AUR `v2ray-rs` and `v2ray-rs-bin` `0.23.0-1`).
- **Verified SHA-256 digests:**
  - `v2ray-rs-x86_64-linux.tar.gz`: `28a318e0bb237a3f47d514d859deb280ce10a05c35de7ebc32ac6db0d8361b0c`
  - `v2ray-rs-x86_64-linux.tar.gz.sha256`: `307df201b5c876ebe07cb47aeadad558544b398bde1329a39c085944f428c99f`
  - `install.sh`: `90110ba511de285c7afdd6b718b0589e8fda09cb820d9c8c5255911f038116f0`
  - `v2ray-rs-x86_64.AppImage`: `a7ab0752bd98a342625c6ca44dc6f1834ffcd3ca85df6cccecff75cd7a0b5895`
  - `v2ray-rs-x86_64.AppImage.sha256`: `e6b1d27a98b8af836b04597a5d8a9f6702263124145097584696dce3d10b47eb`
  - `install-appimage.sh`: `5907183e632c542e08d3b46796dcabc5c7a9e534b5de14b1ff415667dee1820f`
  - `PKGBUILD`: `76377cd7e7de1c86d74521e954427512ba3e9879239601fc7224cdaaaa671e63` (source archive `3850d5b1064c6e324d5804464e811382f4e73c1dd2b4bf08733e8b1386ede4e5`)
  - `PKGBUILD-bin`: `c49523f0899848f3be6c9936acdef05836dce16ced6e6f7ea85dd6a87ef20ecf` (tarball `28a318e0bb237a3f47d514d859deb280ce10a05c35de7ebc32ac6db0d8361b0c`)
  - `v2ray-rs.install`: `e95f566e9fd5434551f50a63603fc2244b03ad7ea8cf108056c3592db4d5fcce`
  - Certified `bin/v2ray-rs`: `39ecfbb399c7903b798ca949bd09cdd723d58f91980b7fcdf13bd89b8e94601b` (matches `docs/qualification/v0.23.0.json`)
  - Tagged source archive (`archive/v0.23.0.tar.gz`): `3850d5b1064c6e324d5804464e811382f4e73c1dd2b4bf08733e8b1386ede4e5`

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
  1. **Stop the running app cleanly**: disconnect or stop any active proxy session and confirm no pending cleanup or TUN recovery journal (`<state-dir>/tun_session.v1.json`, default `~/.local/state/v2ray-rs/tun_session.v1.json`) remains. Quit `v2ray-rs` completely - close the main window and exit from the system tray icon so StatusNotifierItem/D-Bus teardown finishes and `<runtime-dir>/v2ray-rs.lock` is released.
  2. **Back up profile data**: copy `~/.config/v2ray-rs/` and `~/.local/share/v2ray-rs/` before downgrading. Live `v0.22.1 -> v0.23.0 -> v0.22.1` profile upgrade and downgrade verification passed against the published tarball and AppImage artifacts in isolated headless containers (settings, subscriptions, manual nodes, routing rules, stable IDs, and lock release intact; GTK-free `V2RAY_RS_VERSION=0.22.1` fails closed leaving the prefix unchanged).
  3. **Uninstall the current install method if switching methods**: both `install.sh` and `install-appimage.sh` write `share/applications/com.github.v2ray-rs.desktop` while installing different binaries (`bin/v2ray-rs` vs `bin/v2ray-rs.AppImage`). If switching between the tarball installer and the AppImage installer in the same prefix, run `--uninstall` on the existing method first (`V2RAY_RS_INSTALL_DIR=<prefix> sh install.sh --uninstall` or `V2RAY_RS_INSTALL_DIR=<prefix> sh install-appimage.sh --uninstall`) so no orphaned binary remains.
  4. **Reinstall `v0.22.1` using the matching method**:
     - **Tarball (`install.sh`, requires GTK4 `>= 4.18` and libadwaita `>= 1.7` runtime libraries on the host; `v0.22.1`'s installer expects `V2RAY_RS_VERSION=0.22.1` without a leading `v` when overridden, does not install `share/licenses/v2ray-rs/LICENSE`, and bakes the `v0.22.1` archive URL):**
       ```bash
       curl -fsSLO https://github.com/victorzhuk/v2ray-rs/releases/download/v0.22.1/install.sh
       sh install.sh
       ```
       (With an unpinned `0.23.x` installer instead, `V2RAY_RS_VERSION=0.22.1 sh install.sh` also selects the GTK runtime check.)
     - **AppImage (`install-appimage.sh`; `v0.22.1`'s AppImage bundles GTK/libadwaita rather than `libxkbcommon`, and `v0.22.1`'s installer omits the newer `0.23.x` pre-prefix `--help` self-check and quoted `Exec=` encoding):**
       ```bash
       curl -fsSLO https://github.com/victorzhuk/v2ray-rs/releases/download/v0.22.1/install-appimage.sh
       sh install-appimage.sh
       ```
       (With the `0.23.x` installer instead, `sh install-appimage.sh --version v0.22.1` also downloads and installs `v0.22.1`.)
     - **Arch Linux (`pacman`)**: check which package is installed (`pacman -Q v2ray-rs v2ray-rs-bin`). Because `v2ray-rs-bin` declares `provides`/`conflicts` on `v2ray-rs`, uninstall the currently installed package name first only when switching between `v2ray-rs` and `v2ray-rs-bin` (`sudo pacman -Rns v2ray-rs-bin` or `sudo pacman -Rns v2ray-rs`). Then install the matching `v0.22.1-1` package file:
       ```bash
       sudo pacman -U ./v2ray-rs-bin-0.22.1-1-x86_64.pkg.tar.zst   # for v2ray-rs-bin
       sudo pacman -U ./v2ray-rs-0.22.1-1-x86_64.pkg.tar.zst       # for v2ray-rs
       ```
       If the older package is not in `/var/cache/pacman/pkg/`, build it from the `v0.22.1` `PKGBUILD-bin` / `PKGBUILD` + `v2ray-rs.install` release assets or the AUR `v2ray-rs` / `v2ray-rs-bin` `0.22.1-1` recipe (`makepkg -si`). The Arch install hook preserves the `v2ray-rs` group and `v2ray-rs-bypass` user across reinstall.
  5. **Handle relocated privileged helpers in `/usr/local/lib/v2ray-rs/`**: neither `--uninstall` removes `/usr/local/lib/v2ray-rs/v2ray-rs-netctl` or `/usr/local/lib/v2ray-rs/v2ray-rs-antidpi`. Because runtime helper selection (`pick_bin`) prefers a relocated copy when bundled helpers lack capabilities, remove stale `0.23.x` relocated helpers (`sudo rm -f /usr/local/lib/v2ray-rs/v2ray-rs-netctl /usr/local/lib/v2ray-rs/v2ray-rs-antidpi`) or, after an AppImage downgrade, re-run **Grant TUN Privileges** in `v0.22.1` so the `v0.22.1` helpers replace the newer relocated binaries.
  6. **Launch and verify**: start `v2ray-rs` against the existing profile without resetting data and confirm settings, subscriptions, manual nodes, routing rules, and backend startup behave as expected.

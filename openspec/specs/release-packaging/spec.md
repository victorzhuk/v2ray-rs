# release-packaging Specification

## Purpose
Defines reproducible version resolution for CI and manual release builds, Linux package build and runtime metadata, workspace-complete Makefile targets, and documentation parity across the nine-crate repository.

## Requirements

### Requirement: Release workflow resolves version across tag and dispatch triggers
The GitHub release workflow SHALL derive the package version from a `v*` tag ref when triggered by a tag push and from `[workspace.package].version` in `Cargo.toml` when triggered via `workflow_dispatch`, passing that numeric `X.Y.Z` version to both the tarball and AppImage build jobs.

#### Scenario: Branch workflow_dispatch builds AppImage installer with Cargo version
- **WHEN** `release.yml` is triggered manually via `workflow_dispatch` on `master`
- **THEN** the `appimage` job SHALL pass the numeric `Cargo.toml` workspace version to `scripts/gen-installer-appimage.sh` instead of the branch name `"master"` and SHALL succeed without failing version validation

#### Scenario: Tag push uses tag version verified against Cargo.toml
- **WHEN** `release.yml` is triggered by pushing tag `v0.10.2`
- **THEN** both `tarball` and `appimage` jobs SHALL build artifacts stamped with `0.10.2` after verifying `Cargo.toml` matches

### Requirement: Arch source package builds and installs required binaries
`pkg/archlinux/PKGBUILD` SHALL include `protobuf` in `makedepends`.
It SHALL build `v2ray-rs-ui`, `v2ray-rs-daemon`, `v2ray-rs-cli`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi`.
It SHALL install each binary under `/usr/bin` with mode `755`.
It SHALL ship the systemd system and user units disabled by default.
It SHALL include the `sysusers.d` and `tmpfiles.d` fragments.
The install hook SHALL tighten privileged helper permissions and preserve system identities.

#### Scenario: Arch source PKGBUILD declares protobuf makedepend
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected or built in a clean Arch chroot
- **THEN** `makedepends` SHALL include `protobuf` alongside `rust` and `cargo` so `prost-build` finds `protoc`

#### Scenario: Arch source PKGBUILD builds and installs the anti-DPI helper
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected
- **THEN** its `build()` SHALL include `-p v2ray-rs-antidpi` and `package()` SHALL install `v2ray-rs-antidpi` to `/usr/bin` with mode `755`

#### Scenario: Arch source PKGBUILD builds and installs daemon, CLI, and service units
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected
- **THEN** its `build()` SHALL include `-p v2ray-rs-daemon` and `-p v2ray-rs-cli`
- **AND** `package()` SHALL install `v2ray-rsd` and `v2ray-rsctl` under `/usr/bin` with mode `755`
- **AND** `package()` SHALL include the systemd system and user units, `sysusers.d`, and `tmpfiles.d` without enabling any service

### Requirement: Debian package metadata covers assets and helpers
`[package.metadata.deb]` in `crates/ui/Cargo.toml` SHALL reference existing icon, desktop, and service files.
It SHALL include `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi` with mode `755`.
It SHALL include the systemd system and user units, `sysusers.d`, `tmpfiles.d`, and `/etc/init.d/v2ray-rsd`.
The systemd and SysV services SHALL be disabled by default.
It SHALL declare runtime shared-library dependencies.

#### Scenario: Debian package metadata references existing assets and helpers
- **WHEN** `[package.metadata.deb]` in `crates/ui/Cargo.toml` is validated against repository paths and release binaries
- **THEN** every static icon, desktop, and service asset path SHALL exist in the repository
- **AND** `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi` SHALL map to `/usr/bin/` with mode `755`

### Requirement: Makefile covers all workspace crates
The root `Makefile` SHALL define `build-*` and `test-*` targets for all 12 crates: `core`, `subscription`, `process`, `netctl`, `run`, `tun-session`, `tray`, `protocol`, `daemon`, `cli`, `ui`, and `antidpi`.
Aggregate check, lint, fix, and documentation targets SHALL pass `--workspace`.
The `dist` target SHALL stage `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, static musl helpers, and Linux service files.

#### Scenario: Aggregate check and per-crate targets cover every crate
- **WHEN** a developer runs `make check`, `make check-all`, or per-crate `make build-<crate>` / `make test-<crate>` targets
- **THEN** aggregate targets SHALL check and lint all 12 crates, including `v2ray-rs-protocol`, `v2ray-rs-daemon`, and `v2ray-rs-cli`
- **AND** per-crate build and test targets SHALL address all 12 crates

#### Scenario: dist tarball carries the anti-DPI helper
- **WHEN** `make dist` completes and the tarball is listed
- **THEN** `dist` SHALL build the helpers statically against musl and stage `bin/v2ray-rs-antidpi` beside the other binaries
- **AND** the tarball installer and uninstaller SHALL treat `v2ray-rs-antidpi` as an installed binary

#### Scenario: dist tarball carries daemon, CLI, and service files
- **WHEN** `make dist` completes and the tarball is listed
- **THEN** the staged release tree SHALL contain `bin/v2ray-rsd`, `bin/v2ray-rsctl`, and the shipped systemd and SysV service templates

### Requirement: Repository documentation reflects workspace boundaries and release assets
`AGENTS.md` and `docs/ARCHITECTURE.md` SHALL map source modules and all 12 workspace crates.
They SHALL describe the daemon, IPC, CLI, and thin GUI boundaries.
`docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, and `CONTRIBUTING.md` SHALL describe systemd and SysV setup, `v2ray-rsctl`, `import-user-data`, and packaged assets.

#### Scenario: Architecture and contributor docs match Cargo manifests and file tree
- **WHEN** source modules, workspace boundaries, or release assets change
- **THEN** documentation SHALL match module declarations, Cargo manifests, service units, and packaged files
- **AND** `AGENTS.md` and `docs/ARCHITECTURE.md` SHALL distinguish direct Cargo dependencies from external executables
- **AND** documentation SHALL cover `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-protocol`, systemd and SysV setup, and `import-user-data`
- **AND** documentation SHALL cover process supervision, DNS pinning, `WorkspaceStore`, `subscription_blobs/`, and `v2ray-rs.install`
- **AND** documentation SHALL cover the tested compiler floor, `protobuf-compiler`, bounded tests, and `.agents/skills/` paths

#### Scenario: Existing documentation remains accurate
- **WHEN** service packaging changes the workspace
- **THEN** the module map SHALL identify the shared `desktop/` controller and distinguish production code from test-only code
- **AND** `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, and `CONTRIBUTING.md` SHALL match current workspace and release behavior
- **AND** `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, Makefile help, and `PKGBUILD` comments SHALL match shipped behavior
- **AND** release guidance SHALL describe AppImage locale bundling, tarball extraction by the `appimage` job, and `check-pkgbuild-version.sh` arguments
- **AND** Arch hook guidance SHALL identify `groupadd` and `useradd`, not `systemd-sysusers`, as the hook's identity provisioning commands
- **AND** related guidance SHALL retain pixmap-only tray rendering, Real Delay under `Preferences → Network`, the three-argument `grant()`, and `netctl reserve`

#### Scenario: Renderer adoption changes the compiler requirement
- **WHEN** a renderer changes the supported compiler floor
- **THEN** the workspace, toolchain pin, CI, packaging, and contributor instructions SHALL agree before integration
- **AND** default, alternate, and combined feature selections SHALL build on that toolchain while both frontends exist

### Requirement: Installers require verified downloads
Both release installers SHALL verify the payload SHA-256 before extraction, execution, or prefix modification.

#### Scenario: Verification unavailable or unsuccessful
- **WHEN** the verifier is missing, hashing fails, or the expected digest is unavailable, malformed, or mismatched
- **THEN** installation SHALL exit unsuccessfully and preserve the existing installation, including in quiet mode

#### Scenario: Verified alternative version
- **WHEN** an explicitly selected version has a matching release checksum
- **THEN** both installers SHALL accept its verified payload

### Requirement: Arch helper privileges require restricted access
Arch installation and upgrade SHALL verify root ownership, the v2ray-rs group, and restricted execute permissions before enabling helper privileges. The anti-DPI helper SHALL be provisioned with `root:v2ray-rs` ownership, mode `0750`, and file capabilities `cap_net_admin,cap_net_raw+ep`, verified via `getcap` before the hook reports success.

#### Scenario: Provisioning fails halfway
- **WHEN** either helper — route helper, wrapper, or anti-DPI helper — fails ownership, permission, privilege, or final-state verification
- **THEN** the hook SHALL report failure and remove any partially applied privileges, including the anti-DPI capability, reporting any failed cleanup

#### Scenario: Successful provisioning
- **WHEN** provisioning succeeds
- **THEN** netctl SHALL have mode 0750 and CAP_NET_ADMIN, the wrapper SHALL have mode 4750, and the anti-DPI helper SHALL have mode 0750 and `cap_net_admin,cap_net_raw` — all owned by root:v2ray-rs

#### Scenario: Removal revokes anti-DPI capabilities
- **WHEN** the package is removed
- **THEN** the hook SHALL remove the file capabilities from the anti-DPI helper alongside the route helper's, without touching the retained group and bypass account

### Requirement: Arch removal preserves system identities
Package removal SHALL preserve the bypass account and access group.

#### Scenario: Existing account and group
- **WHEN** the package is installed and removed on a system with existing service identities
- **THEN** their UID, GID, and existing memberships SHALL remain intact

#### Scenario: System backend grants remain under administrator control
- **WHEN** an uninstall removes package-owned helpers
- **THEN** it SHALL explain that prior system-backend capability grants are not automatically revoked
- **AND** it SHALL advise reviewing the actual backend with its administrator

### Requirement: Grant confirmation uses verified destinations
The grant SHALL return a receipt only after identity, mode, capability, and enrollment verification succeeds.
The receipt SHALL identify the backend, route helper, and optional targeted anti-DPI helper.
The UI SHALL verify the receipt destinations with a fresh probe before reporting success.

#### Scenario: Targeted anti-DPI helper is not ready at the receipt path
- **WHEN** a grant receipt names an anti-DPI helper and the fresh probe reports another path or a non-ready verdict
- **THEN** the UI SHALL NOT report grant success

#### Scenario: Optional anti-DPI helper was not targeted
- **WHEN** the receipt omits the anti-DPI helper
- **THEN** an unrelated fixable or package-repair verdict SHALL NOT fail the grant
- **AND** a terminal anti-DPI verdict SHALL fail confirmation

### Requirement: AppImage installer TUN guidance names the tarball installer and tolerates unset USER
When the AppImage installer prints post-install TUN setup instructions, the system-wide install command SHALL reference the release tarball installer URL (`install.sh`) rather than the AppImage installer URL, and group-enrollment guidance SHALL succeed under strict unset-variable shell execution when `USER` is unset in the environment.

#### Scenario: Fresh install in a minimal environment without USER or v2ray-rs group
- **WHEN** `install-appimage.sh` runs with `USER` unset on a system where the `v2ray-rs` group does not exist
- **THEN** the installer SHALL exit with status `0` after printing TUN instructions whose system-wide install command points to `.../install.sh`

### Requirement: Release workflow verifies PKGBUILD versions and stamps release asset checksums
Before publishing a tag, the release SHALL verify that both Arch recipe versions match the workspace and tag.
Version verification SHALL treat each recipe path as one argument.
Uploaded `PKGBUILD` and `PKGBUILD-bin` SHALL contain concrete SHA-256 digests, not `SKIP`.

#### Scenario: Stage both recipes before replacement
- **WHEN** the release stamps the Arch recipes
- **THEN** it SHALL check the `sha256sum` exit status before parsing output
- **AND** it SHALL stage both rewritten recipes inside the assets directory with mode `0644` without splitting temporary paths
- **AND** it SHALL validate both complete staged recipes and their digests before replacing either destination

#### Scenario: Tag push with stale PKGBUILD version fails before publication
- **WHEN** either recipe fails verification or a checksum command fails (even in POSIX `sh` without `pipefail`)
- **THEN** neither staged recipe SHALL be replaced and no release or AUR publication SHALL run

#### Scenario: Second recipe failure leaves first untouched
- **WHEN** `PKGBUILD-bin` validates but `PKGBUILD` fails post-rewrite checks (such as a stray `SKIP` token)
- **THEN** `PKGBUILD-bin` SHALL remain unmutated in `$assets`

#### Scenario: Published PKGBUILD release assets contain concrete SHA-256 digests
- **WHEN** both source and binary recipes validate
- **THEN** `PKGBUILD` SHALL carry the tagged archive's 64-hex digest
- **AND** `PKGBUILD-bin` SHALL carry the built Linux tarball's 64-hex digest

### Requirement: Installers validate the complete payload before writing
Installers SHALL normalize explicit versions and apply payload-specific runtime checks, asset requirements, and guidance.
The tarball installer SHALL validate all required binaries and share files before writing to the prefix.
The AppImage installer SHALL extract the verified payload, validate its assets, and pass its self-check before writing to the prefix.
Failed checks SHALL leave existing installations intact.

#### Scenario: Install prefix is relative
- **WHEN** `V2RAY_RS_INSTALL_DIR` is relative
- **THEN** the installer SHALL reject it or canonicalize `$PREFIX` before `is_nosuid` checks and desktop `Exec=` generation

#### Scenario: Installation receives an interruption signal
- **WHEN** the installer receives `SIGINT` or `SIGTERM`
- **THEN** it SHALL clean up and exit non-zero

#### Scenario: Client does not accept URIs
- **WHEN** `CliArgs` does not accept URI arguments
- **THEN** the installer SHALL omit `%U` from desktop `Exec=` lines

#### Scenario: Special-character prefix is safely escaped in setup_path
- **WHEN** `V2RAY_RS_INSTALL_DIR` contains `"`, `$`, `` ` ``, or `\` with `setup_path` enabled
- **THEN** generated `env`, `env.fish`, and shell rc lines SHALL preserve the literal path without command substitution

#### Scenario: Piped install does not copy CWD LICENSE
- **WHEN** `install-appimage.sh` runs via `curl ... | sh` from a directory containing another project's `LICENSE`
- **THEN** it SHALL NOT copy the unrelated `LICENSE` into `$PREFIX/share/licenses/v2ray-rs/`

#### Scenario: Older verified archive is accepted
- **WHEN** the user selects an older verified GTK or pre-daemon payload on a host with the required runtime but without development metadata
- **THEN** the installer SHALL accept the normalized version and use that release's asset set and guidance
- **AND** the installer SHALL NOT require `v2ray-rsd` or `v2ray-rsctl` for those payloads

#### Scenario: Tarball helper requirements vary by version
- **WHEN** the installer validates a tarball
- **THEN** it SHALL require `v2ray-rs-antidpi`, `v2ray-rsd`, `v2ray-rsctl`, and service assets only for releases that ship them

#### Scenario: AppImage bundles v2ray-rsd for zero-setup user mode
- **WHEN** the AppImage payload is built and validated
- **THEN** it SHALL bundle `v2ray-rsd` beside `v2ray-rs`
- **AND** launching the AppImage SHALL start `v2ray-rsd` in user mode without prior system service installation

#### Scenario: Installed client detaches and reattaches
- **WHEN** each current Linux package runs in an isolated profile without a preinstalled service
- **THEN** GUI Quit SHALL leave the same daemon reachable for a status request and subsequent GUI launch
- **AND** explicit daemon shutdown SHALL release the profile before rollback or fixture cleanup

#### Scenario: Damaged archive changes nothing
- **WHEN** a required asset is missing or the AppImage self-check fails
- **THEN** installation SHALL fail before modifying anything under the prefix

#### Scenario: Prefix contains spaces or replacement metacharacters
- **WHEN** the user installs an AppImage into such a prefix
- **THEN** the installed desktop entry SHALL launch the exact executable path as one argument
- **AND** the installer SHALL encode the path as one `Exec=` argument without interpolating it through `sed`

#### Scenario: Prefix contains a literal percent sign
- **WHEN** the installation prefix contains `%`
- **THEN** the desktop entry SHALL pass the absolute AppImage path as a positional argument to a fixed `exec "$@"` command without evaluating it as shell source or environment assignments
- **AND** the entry SHALL pass desktop validation and launch through GLib with the original path intact

### Requirement: Arch removal distinguishes verified revocation
The Arch hook SHALL treat command success and the postcondition independently: a failed `setcap -r` or `chmod`, or a `getcap` invocation that cannot produce a verdict, SHALL be reported as unverified rather than as absence, for provisioning cleanup and for package removal.

#### Scenario: Unverifiable revocation is not success
- **WHEN** `getcap` fails to run or exits non-zero while checking a helper
- **THEN** the hook SHALL report the capability state as unresolved and fail the revocation step rather than claiming the privileges were removed

### Requirement: Staged catalogs are compiled from the current sources
The release staging step SHALL compile each shipped `.mo` from the tracked `.po` with `msgfmt` and SHALL fail when `msgfmt` is unavailable or a known translated key is missing from the staged catalog. It SHALL NOT copy a stale tracked `.mo`.

#### Scenario: Newly translated key reaches the staged payload
- **WHEN** a new user-facing string is added to the catalogs and a release tree is staged
- **THEN** `msgunfmt` on the staged `ru_RU` catalog SHALL contain that key

### Requirement: Debian asset sources resolve from the crate manifest
`[package.metadata.deb]` asset source paths that are not Cargo target artifacts SHALL be relative to the crate directory containing the manifest, and every one SHALL exist there. Cargo target artifacts SHALL keep their `target/release/...` form.

#### Scenario: Debian asset set resolves
- **WHEN** the Debian metadata is resolved from `crates/ui/Cargo.toml`
- **THEN** every static asset path SHALL resolve to an existing repository file and every listed binary SHALL resolve to the release artifact

### Requirement: CI checks all privileged test features and uninstallers report accurate cleanup
CI SHALL type-check `v2ray-rs-antidpi/privileged-tests` alongside `v2ray-rs-process` and `v2ray-rs-netctl`, `scripts/install.sh --uninstall` SHALL report relocated helper cleanup instead of `setcap -r` on already-deleted prefix binaries, and AppImage scripts and `docs/RELEASE.md` SHALL document `v2ray-rs-antidpi` parity.

#### Scenario: CI checks antidpi privileged tests
- **WHEN** the CI clippy/check workflow runs
- **THEN** `cargo check --workspace --all-targets` SHALL enable `v2ray-rs-antidpi/privileged-tests` alongside the other privileged test features

#### Scenario: Tarball uninstaller prints valid cleanup steps
- **WHEN** `scripts/install.sh --uninstall` removes binaries under `$PREFIX/bin`
- **THEN** its printed follow-up commands SHALL reference `/usr/local/lib/v2ray-rs/` relocated helpers rather than `setcap -r` on deleted `$PREFIX/bin` files

### Requirement: AUR publication follows the qualified release
The AUR workflow SHALL accept only a release workflow call, declare `permissions: contents: read` at workflow level (matching `release.yml`, which grants `contents: write` only on its `release` job), and pin third-party/write/secret-bearing GitHub Actions to 40-char commit SHAs. The release workflow SHALL call it only after successful qualification, packaging, and release publication for the same revision and artifacts. Standalone dispatch SHALL NOT publish to AUR.

#### Scenario: Build, test, and AUR jobs hold read-only token
- **WHEN** `.github/workflows/release.yml` and `aur-publish.yml` are inspected
- **THEN** workflow-level `permissions` SHALL be `contents: read` and only the `release` job SHALL declare `contents: write`

#### Scenario: Publication cannot bypass qualification
- **WHEN** qualification is missing, fails, or identifies a different revision or artifact
- **THEN** the release SHALL NOT publish to AUR

### Requirement: Package smoke exercises installed graphical clients
Release checks SHALL install the staged tarball and AppImage with their generated installers and launch the installed entries.
AppImage checks SHALL NOT substitute manual extraction.
Both Arch recipes SHALL pass a bounded installed GUI launch.
The tarball and AppImage SHALL pass interactive smoke on X11 and native Wayland before publication.

#### Scenario: No-display hang or crash fails smoke check
- **WHEN** the no-display probe in `smoke-gpui-package.sh` runs
- **THEN** only exit `1` SHALL pass
- **AND** exit `0`, timeout (`124`), and signal or command errors (`>= 126`) SHALL fail the smoke check

#### Scenario: tarball-smoke executes uploaded install.sh artifact
- **WHEN** `tarball-smoke` runs in `release.yml`
- **THEN** it SHALL run the `install.sh` downloaded from the `tarball` artifact without overwriting it

#### Scenario: Tarball and AppImage smoke on each display backend
- **WHEN** the release checks exercise an installed tarball or AppImage on X11 or native Wayland
- **THEN** the check SHALL verify a rendered, nonblank client baseline
- **AND** the check SHALL verify a visible Preferences transition and a known translated label
- **AND** the app SHALL exit cleanly within the shutdown deadline

#### Scenario: Unusable or missing display
- **WHEN** required display support is missing or the native Wayland leg falls back to XWayland
- **THEN** the check SHALL fail and block publication

#### Scenario: Wayland window without working content
- **WHEN** a native Wayland client window exists but has a blank baseline, cannot open Preferences, or lacks the expected translated label
- **THEN** the package check SHALL fail

#### Scenario: Installed package verification
- **WHEN** release checks exercise the staged AppImage and Arch packages
- **THEN** the AppImage SHALL install through its generated installer and launch through its installed entry
- **AND** both installed Arch packages SHALL open a GUI within the deadline

### Requirement: Linux frontend promotion requires package evidence

The source tree MAY default to GPUI during qualification. The published GTK release SHALL remain current until unpublished GPUI packages pass the full application workflow, graphics, performance, installation and rollback checks. After promotion, standard builds and release packages SHALL select only GPUI with geodata fetching enabled. GTK SHALL remain selectable for source builds. Publication SHALL require passing quality and packaging checks for the tagged revision.

#### Scenario: An acceptance result is missing

- **WHEN** a required check fails, skips, times out or applies only to the prototype
- **THEN** the candidate SHALL remain unpublished and SHALL NOT replace the published release

#### Scenario: Passing packages with stale qualification
- **WHEN** package checks pass but the qualification report is incomplete or identifies a different revision or candidate digest
- **THEN** the release workflow SHALL block both publication and the downstream AUR job

#### Scenario: The qualified default ships

- **WHEN** standard Cargo builds, the release tarball, AppImage and both Arch packages are exercised after promotion
- **THEN** each SHALL launch the same frontend with the same profile semantics and the installed command SHALL remain `v2ray-rs`

### Requirement: Linux packages declare the selected runtime

The GPUI tarball SHALL require no glibc symbol newer than 2.41. Arch recipes, Debian metadata, installer checks and installation instructions SHALL match the tested runtime for their payload. GPUI packages SHALL work without GTK4 and libadwaita installed. The AppImage SHALL run on Ubuntu 24.04 with the documented host dependencies.

#### Scenario: Installing on a clean host

- **WHEN** a supported host provides the documented GPUI runtime without GTK development packages or a source checkout
- **THEN** installation and launch SHALL succeed with the desktop entry, icons, and English and Russian catalogs available

#### Scenario: Restoring the previous version

- **WHEN** the current installer selects a verified GTK release by version
- **THEN** dependency checks SHALL reflect that release and a missing required runtime SHALL be reported before replacing an existing installation

### Requirement: Packaged graphical sessions must be usable

The release checks SHALL demonstrate a rendered, interactive window and orderly shutdown on X11 and native Wayland for the staged tarball and AppImage. Missing displays or unusable renderers SHALL fail the required check.

#### Scenario: Validating each display backend

- **WHEN** the installed application opens an isolated profile on each required display backend
- **THEN** the test SHALL verify the backend in use, observe a rendered window, exercise a visible state change and observe successful exit on SIGTERM within the test deadline

#### Scenario: Blank window or fallback to XWayland

- **WHEN** the process creates a window without usable content or the native Wayland test only reaches XWayland
- **THEN** the release check SHALL fail even if `--help` and window discovery succeed

### Requirement: Linux frontend replacement remains reversible

The first GPUI release SHALL retain a verified, versioned GTK rollback target. Rehearsal SHALL establish that the previous release can reopen the same isolated profile after the GPUI build saves changes and exits cleanly, without a reset, schema downgrade or simultaneous writers.

#### Scenario: Reopening with the last shipped GTK artifact

- **WHEN** a GTK fixture is opened, edited and closed in GPUI and reopened with the previous GTK artifact
- **THEN** settings, subscriptions, manual nodes and routing rules SHALL reflect the intended edits and preserve untouched entries and stable IDs
- **AND** incompatible profile stamps, data loss or residual session ownership SHALL block promotion

### Requirement: Linux GTK remains available as a source build

The project SHALL retain the GTK implementation, its optional dependencies, resources and both frontend features across releases. CI SHALL continue to check and test the GTK frontend separately.

#### Scenario: A contributor selects GTK after GPUI promotion

- **WHEN** a contributor runs `cargo build --locked --release -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch` on a supported GTK development host
- **THEN** the resulting executable SHALL launch GTK with geodata fetching enabled and exclude GPUI

#### Scenario: A contributor enables both frontend features

- **WHEN** a contributor builds with both `gtk-ui` and `gpui-ui` enabled
- **THEN** the executable SHALL launch GPUI without starting a second frontend

#### Scenario: The first GPUI release completes observation

- **WHEN** the next release candidate passes the package and rollback checks
- **THEN** standard Linux packages SHALL continue to ship only GPUI without GTK dependencies
- **AND** the documented GTK source build and its CI coverage SHALL remain available

#### Scenario: A blocking regression requires rollback

- **WHEN** the release review finds a blocking regression
- **THEN** the project SHALL pause rollout and preserve the verified GTK rollback artifact and historical installer checks
- **AND** the current GTK source build SHALL remain available

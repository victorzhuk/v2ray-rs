## RENAMED Requirements

- FROM: `### Requirement: Makefile covers all nine workspace crates`
- TO: `### Requirement: Makefile covers all workspace crates`

## MODIFIED Requirements

### Requirement: Arch source package builds and installs required binaries
`pkg/archlinux/PKGBUILD` SHALL declare `protobuf` in `makedepends`, build `v2ray-rs-ui`, `v2ray-rs-daemon`, `v2ray-rs-cli`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi`, and install them under `/usr/bin` (`755`) plus systemd system/user units, `sysusers.d`, and `tmpfiles.d` disabled by default. The install hook SHALL tighten privileged helpers and preserve system identities.

#### Scenario: Arch source PKGBUILD declares protobuf makedepend
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected or built in a clean Arch chroot
- **THEN** `makedepends` SHALL include `protobuf` alongside `rust` and `cargo` so `prost-build` finds `protoc`

#### Scenario: Arch source PKGBUILD builds and installs the anti-DPI helper
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected
- **THEN** its `build()` SHALL include `-p v2ray-rs-antidpi` and `package()` SHALL install `v2ray-rs-antidpi` to `/usr/bin` with mode `755`

#### Scenario: Arch source PKGBUILD builds and installs daemon, CLI, and service units
- **WHEN** `pkg/archlinux/PKGBUILD` is inspected
- **THEN** its `build()` SHALL include `-p v2ray-rs-daemon` and `-p v2ray-rs-cli`
- **AND** `package()` SHALL install `v2ray-rsd` and `v2ray-rsctl` to `/usr/bin` with mode `755` plus systemd system/user units, `sysusers.d`, and `tmpfiles.d` disabled by default

### Requirement: Debian package metadata covers assets and helpers
`[package.metadata.deb]` in `crates/ui/Cargo.toml` SHALL reference existing icons and service files, include `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi` with mode `755`, include systemd system/user units, `sysusers.d`, `tmpfiles.d`, and `/etc/init.d/v2ray-rsd` disabled by default, and declare runtime shared-library dependencies.

#### Scenario: Debian package metadata references existing assets and helpers
- **WHEN** `[package.metadata.deb]` in `crates/ui/Cargo.toml` is validated against repository paths and release binaries
- **THEN** every static icon, desktop, and service asset path SHALL exist in the repository
- **AND** `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-netctl`, `v2ray-rs-run`, and `v2ray-rs-antidpi` SHALL be mapped to `/usr/bin/` with mode `755`

### Requirement: Makefile covers all workspace crates
The root `Makefile` SHALL define per-crate `build-*` and `test-*` targets for all 12 workspace crates (`core`, `subscription`, `process`, `netctl`, `run`, `tun-session`, `tray`, `protocol`, `daemon`, `cli`, `ui`, `antidpi`) and pass `--workspace` on aggregate targets. `dist` SHALL stage `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, static musl helpers, and Linux service files.

#### Scenario: Aggregate check and per-crate targets cover every crate
- **WHEN** a developer runs `make check`, `make check-all`, or per-crate `make build-<crate>` / `make test-<crate>` targets
- **THEN** `v2ray-rs-protocol`, `v2ray-rs-daemon`, `v2ray-rs-cli`, `v2ray-rs-netctl`, `v2ray-rs-run`, `v2ray-rs-antidpi`, and `v2ray-rs-tun-session` SHALL be checked, linted, and addressable alongside the other 5 crates

#### Scenario: dist tarball carries the anti-DPI helper
- **WHEN** `make dist` completes and the tarball is listed
- **THEN** the staged release tree SHALL contain `bin/v2ray-rs-antidpi` beside the other binaries, and the tarball installer and uninstaller SHALL treat it as one of the installed binaries

#### Scenario: dist tarball carries daemon, CLI, and service files
- **WHEN** `make dist` completes and the tarball is listed
- **THEN** the staged release tree SHALL contain `bin/v2ray-rsd`, `bin/v2ray-rsctl`, and the shipped systemd and SysV service templates

### Requirement: Repository documentation reflects workspace boundaries and release assets
`AGENTS.md` and `docs/ARCHITECTURE.md` SHALL map all 12 workspace crates, document the separated daemon/IPC/CLI/thin-GUI boundaries, and separate Cargo dependencies from external executables. `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `README.md`, and `CONTRIBUTING.md` SHALL document systemd/SysV setup, `v2ray-rsctl`, `import-user-data`, and packaged assets.

#### Scenario: Architecture and contributor docs match Cargo manifests and file tree
- **WHEN** source modules, workspace boundaries, or release assets change
- **THEN** documentation SHALL match module declarations, Cargo manifests, service units, and packaged files
- **AND** they SHALL cover `v2ray-rsd`, `v2ray-rsctl`, `v2ray-rs-protocol`, systemd/SysV setup, `import-user-data`, and bounded tests

#### Scenario: Existing documentation remains accurate
- **WHEN** service packaging changes the workspace
- **THEN** the module map SHALL distinguish test and production code and identify the shared desktop adapter
- **AND** `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, Makefile help and PKGBUILD comments SHALL match the shipped behavior
- **AND** documentation SHALL preserve locale, tray, grant, Real Delay, identity provisioning, version check and netctl guidance

#### Scenario: Renderer adoption changes the compiler requirement
- **WHEN** a renderer changes the supported compiler floor
- **THEN** the workspace, toolchain pin, CI, packaging, and contributor instructions SHALL agree before integration
- **AND** default, alternate, and combined feature selections SHALL build on that toolchain while both frontends exist

### Requirement: Installers validate the complete payload before writing
Installers SHALL normalize versions, canonicalize `$PREFIX` (or reject relative overrides), shell-escape `setup_path` writes, exit non-zero on `SIGINT`/`SIGTERM`, avoid piped CWD `LICENSE` copies, omit `%U` unless supported, and validate version-appropriate binaries (`v2ray-rsd`, `v2ray-rsctl`, helpers) and service assets before prefix writes. Failed checks SHALL leave existing installations intact.

#### Scenario: Special-character prefix is safely escaped in setup_path
- **WHEN** `V2RAY_RS_INSTALL_DIR` contains `"`, `$`, `` ` ``, or `\` with `setup_path` enabled
- **THEN** generated `env`, `env.fish`, and shell rc lines SHALL preserve the literal path without command substitution

#### Scenario: Piped install does not copy CWD LICENSE
- **WHEN** `install-appimage.sh` runs via `curl ... | sh` from a directory containing another project's `LICENSE`
- **THEN** it SHALL NOT copy the unrelated `LICENSE` into `$PREFIX/share/licenses/v2ray-rs/`

#### Scenario: Older verified archive is accepted
- **WHEN** the user selects an older verified GTK or pre-daemon payload on a host with the required runtime without development metadata
- **THEN** the installer SHALL accept the normalized version and install using that release's asset set and guidance without requiring `v2ray-rsd` or `v2ray-rsctl`

#### Scenario: Tarball helper requirements vary by version
- **WHEN** the installer validates a tarball
- **THEN** it SHALL require `v2ray-rs-antidpi`, `v2ray-rsd`, and `v2ray-rsctl` only for releases that ship them

#### Scenario: AppImage bundles v2ray-rsd for zero-setup user mode
- **WHEN** the AppImage payload is built and validated
- **THEN** the AppImage SHALL bundle `v2ray-rsd` beside `v2ray-rs` so launching the AppImage auto-spawns user-mode `v2ray-rsd` without prior system service installation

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

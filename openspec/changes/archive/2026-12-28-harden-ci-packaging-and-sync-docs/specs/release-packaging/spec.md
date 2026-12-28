## MODIFIED Requirements

### Requirement: Release workflow verifies PKGBUILD versions and stamps release asset checksums
Before publishing a tag, the release SHALL verify that both Arch recipe versions match the workspace and tag. Version verification SHALL treat each recipe path as one argument. Stamping SHALL capture `sha256sum` exit status before parsing output, stage both rewritten recipes inside the assets directory with mode `0644`, validate both complete staged recipes and their digests before replacing either destination recipe, and avoid word-splitting temp paths. Uploaded `PKGBUILD` and `PKGBUILD-bin` SHALL contain concrete SHA-256 digests, not `SKIP`.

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
Installers SHALL normalize explicit versions, reject relative `V2RAY_RS_INSTALL_DIR` (or canonicalize `$PREFIX`) before `is_nosuid` and desktop `Exec=` generation, shell-escape `"`, `$`, `` ` ``, and `\` when writing `env`, `env.fish`, and shell rc source lines, exit non-zero on `SIGINT`/`SIGTERM` after cleanup, avoid copying an unrelated CWD `LICENSE` on piped `curl | sh` runs, omit `%U` unless `CliArgs` accepts URI arguments, and use payload-specific runtime checks, required files, and guidance. The tarball installer SHALL validate all required binaries and share files before writing the prefix. The AppImage installer SHALL extract the verified payload, validate assets, and pass its self-check before prefix writes. Failed checks SHALL leave existing installations intact.

#### Scenario: Special-character prefix is safely escaped in setup_path
- **WHEN** `V2RAY_RS_INSTALL_DIR` contains `"`, `$`, `` ` ``, or `\` with `setup_path` enabled
- **THEN** generated `env`, `env.fish`, and shell rc lines SHALL preserve the literal path without command substitution

#### Scenario: Piped install does not copy CWD LICENSE
- **WHEN** `install-appimage.sh` runs via `curl ... | sh` from a directory containing another project's `LICENSE`
- **THEN** it SHALL NOT copy the unrelated `LICENSE` into `$PREFIX/share/licenses/v2ray-rs/`

#### Scenario: Older verified archive is accepted
- **WHEN** the user selects an older verified GTK payload on a host with the required runtime but without development metadata
- **THEN** the installer SHALL accept the normalized version and install using the older release's asset set and guidance

#### Scenario: Tarball helper requirements vary by version
- **WHEN** the installer validates a tarball
- **THEN** it SHALL require `v2ray-rs-antidpi` only for releases that ship it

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

### Requirement: AUR publication follows the qualified release
The AUR workflow SHALL accept only a release workflow call, declare `permissions: contents: read` at workflow level (matching `release.yml`, which grants `contents: write` only on its `release` job), and pin third-party/write/secret-bearing GitHub Actions to 40-char commit SHAs. The release workflow SHALL call it only after successful qualification, packaging, and release publication for the same revision and artifacts. Standalone dispatch SHALL NOT publish to AUR.

#### Scenario: Build, test, and AUR jobs hold read-only token
- **WHEN** `.github/workflows/release.yml` and `aur-publish.yml` are inspected
- **THEN** workflow-level `permissions` SHALL be `contents: read` and only the `release` job SHALL declare `contents: write`

#### Scenario: Publication cannot bypass qualification
- **WHEN** qualification is missing, fails, or identifies a different revision or artifact
- **THEN** the release SHALL NOT publish to AUR

### Requirement: Package smoke exercises installed graphical clients
Release checks SHALL install the staged tarball and AppImage with their generated installers (without regenerating `install.sh` inside `tarball-smoke`) and launch the installed entries. AppImage checks SHALL NOT substitute manual extraction. No-display smoke checks SHALL fail on exit `0`, timeout (`124`), or signal/command errors (`>= 126`), asserting expected error exit `1`. Both Arch recipes SHALL pass a bounded installed GUI launch. The tarball and AppImage SHALL pass interactive smoke on X11 and native Wayland before publication.

#### Scenario: No-display hang or crash fails smoke check
- **WHEN** the no-display probe in `smoke-gpui-package.sh` exits `0`, times out (`124`), or crashes (`139`)
- **THEN** `smoke-gpui-package.sh` SHALL exit non-zero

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

### Requirement: Repository documentation reflects workspace boundaries and release assets
`AGENTS.md` and `docs/ARCHITECTURE.md` SHALL map source modules, identify the shared `desktop/` controller, and separate production and test-only modules. `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, `README.md`, `CONTRIBUTING.md`, `Makefile help`, and `PKGBUILD` comments SHALL describe the nine crates accurately, distinguish direct Cargo dependencies from external executables, match actual workflows (including AppImage locale bundling, `appimage` job unpacking the tarball, `check-pkgbuild-version.sh` args, `groupadd`/`useradd` rather than `systemd-sysusers`, pixmap-only tray rendering, `Preferences → Network` Real Delay location, 3-arg `grant()`, and `netctl reserve`), and remain free of stale claims.

#### Scenario: Architecture and contributor docs match Cargo manifests and file tree
- **WHEN** source modules, workspace boundaries, or release assets change
- **THEN** documentation SHALL match module declarations, Cargo manifests, and packaged files
- **AND** they SHALL cover process supervision, DNS pinning, `WorkspaceStore`, `subscription_blobs/`, `v2ray-rs.install`, the tested compiler floor, `protobuf-compiler`, bounded tests, and `.agents/skills/` paths

#### Scenario: Renderer adoption changes the compiler requirement
- **WHEN** a renderer changes the supported compiler floor
- **THEN** the workspace, toolchain pin, CI, packaging, and contributor instructions SHALL agree before integration
- **AND** default, alternate, and combined feature selections SHALL build on that toolchain while both frontends exist

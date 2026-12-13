## ADDED Requirements

### Requirement: Linux frontend promotion requires package evidence

GTK SHALL remain the default until unpublished GPUI packages pass the full application workflow, graphics, performance, installation and rollback checks. After promotion, standard builds and release packages SHALL select GPUI with geodata fetching enabled. Publication SHALL require passing quality and packaging checks for the tagged revision.

#### Scenario: An acceptance result is missing

- **WHEN** a required check fails, skips, times out or applies only to the prototype
- **THEN** the candidate SHALL remain unpublished and SHALL NOT replace the current default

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

### Requirement: Frontend retirement follows a successful release

The project SHALL retain the GTK build option until the first published GPUI release reaches the next release candidate review with passing package and rollback checks and no unresolved blocking regressions. On success it SHALL retire the GTK implementation and temporary renderer selectors while preserving versioned rollback artifacts.

#### Scenario: A blocking regression remains

- **WHEN** the review identifies a launch, accessibility, data integrity, session cleanup or packaging failure that blocks a supported workflow
- **THEN** retirement SHALL stop and the documented rollback path SHALL remain available

#### Scenario: Retirement completes

- **WHEN** the observation period passes and the temporary options are removed
- **THEN** the default and all-features builds SHALL pass the same release checks without GTK build tools or a frontend selection flag

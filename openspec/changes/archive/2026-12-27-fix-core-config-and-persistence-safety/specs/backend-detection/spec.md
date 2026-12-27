## MODIFIED Requirements

### Requirement: Auto-detect installed backends
The system SHALL keep detected backend binaries visible even when version probing fails, marking them unavailable instead of silently omitting the failure. Executable detection SHALL require regular files (not directories) and ignore empty or relative `PATH` segments.

#### Scenario: Directory named xray in PATH does not shadow real binary
- **WHEN** a directory named `xray` with mode `0755` precedes `/usr/bin/xray` in `PATH`, or `PATH` contains empty or `.` segments
- **THEN** `find_in_path` SHALL ignore the directory and relative/empty segments and locate `/usr/bin/xray`

#### Scenario: Version probe failure remains visible
- **WHEN** a backend binary exists but `version` probing fails
- **THEN** the backend remains listed in onboarding/preferences, is disabled for selection, and displays the probe error

#### Scenario: Single usable backend installed
- **WHEN** exactly one detected backend is available for use
- **THEN** onboarding SHALL auto-select that backend

### Requirement: Version probes drain pipes concurrently and skip redundant onboarding scans
Backend version and capability probes SHALL bind stdin to null and drain stdout and stderr concurrently under byte caps while observing process exit. The five-second version-probe deadline SHALL include process completion and pipe draining. A descendant holding a pipe open SHALL NOT extend the deadline. Completed onboarding SHALL skip the wizard's initial `detect_all()` scan.

#### Scenario: Verbose backend output completes within probe timeout
- **WHEN** a backend writes more than 64 KiB across both streams before exiting
- **THEN** the probe SHALL collect bounded output without deadlocking

#### Scenario: A wrapper leaves a pipe open
- **WHEN** a version wrapper exits but a descendant keeps either pipe open
- **THEN** the version probe SHALL finish or report timeout within its five-second deadline

#### Scenario: Completed onboarding skips startup wizard backend scan
- **WHEN** the application starts with `onboarding_complete = true`
- **THEN** the wizard SHALL NOT run its initial backend scan

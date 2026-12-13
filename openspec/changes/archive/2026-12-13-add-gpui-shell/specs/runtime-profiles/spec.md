# Spec Delta

## ADDED Requirements

### Requirement: Desktop activation preserves profile ownership across builds
Application activation SHALL use the same profile identity and lock policy across installed and development renderers. Only the owner SHALL warm the workspace, migrate files, recover sessions or start background services. Directory overrides SHALL continue to bypass application uniqueness while honoring the runtime lock.

#### Scenario: A second renderer launches on default paths
- **WHEN** a running instance accepts session-bus activation for the same profile on default paths
- **THEN** the caller SHALL request restoration of the existing window, exit with status 0 and leave the profile data and instance stamp unchanged without requiring a second GPU window

#### Scenario: No accepting primary
- **WHEN** activation is unavailable or bypassed and the runtime lock is held
- **THEN** the caller SHALL exit with status 75 without modifying the stamp and report the holder PID if available or an unknown holder otherwise

#### Scenario: Isolated profile and icon installation
- **WHEN** two launches use isolated directory sets and the same profile
- **THEN** both SHALL be able to open independently with distinct tray identities and honor their own icon installation and storage options

### Requirement: Non-graphical command paths
Help, version and supported instance reset operations SHALL retain their existing output, exit, locking and confirmation semantics without requiring a graphical display or GPU.

#### Scenario: Help on a headless host
- **WHEN** the installed command is run with `--help` or `--version` and no display
- **THEN** it SHALL print the requested output to stdout and exit successfully without launching the desktop or backend

#### Scenario: Reset without confirmation
- **WHEN** a reset requiring confirmation is requested without the required acknowledgement
- **THEN** the command SHALL refuse the reset without touching profile contents or opening a window

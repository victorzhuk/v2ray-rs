## MODIFIED Requirements

### Requirement: Legacy recovery evidence survives migration
The legacy `tun_session.json` SHALL remain diagnostic evidence and SHALL NOT be silently converted into kernel ownership. A pending legacy record SHALL block new sessions. Operator command formatting in `legacy_recovery_pending_error` SHALL validate `iface` via `validate_tun_interface_name` before interpolating it. Rollback to an older release SHALL require verified network cleanup first.

#### Scenario: Legacy marker remains intact
- **WHEN** a legacy marker is present
- **THEN** preparation SHALL refuse and the marker SHALL remain byte-identical until explicit recovery

#### Scenario: Malicious interface name in legacy marker is not interpolated
- **WHEN** a legacy `tun_session.json` holds an invalid `iface` containing shell metacharacters
- **THEN** `legacy_recovery_pending_error` SHALL fall back to the validated requested interface instead of interpolating the untrusted string

### Requirement: Anti-DPI settings persistence
The system SHALL persist anti-DPI preferences in `settings.toml` as an `[antidpi]`
section containing `enabled` (bool), `queue` (u16), `strategies` (list of strategy
chain strings), `hostlist_path` (optional string), and `domains` (list of inline
domains). When the section is absent from a previously written `settings.toml`,
the system SHALL load with documented defaults (anti-DPI disabled, queue 200,
empty strategy list, no hostlist, empty domains) without prompting or erroring.
An empty `strategies` list SHALL mean the helper's built-in default strategies.
A section written before this change or by a newer build SHALL deserialize the
recognized fields with defaults for missing ones and SHALL ignore unknown fields.
Settings validation SHALL reject `queue = 0`, more than 16 strategies, empty,
control-containing, or oversized strategy strings, and a blank or
control-containing hostlist path. TUN validation SHALL bound `exclude_processes`
and `exclude_domains` and reject blank or control-containing `exclude_processes`.

#### Scenario: Missing antidpi section in legacy settings
- **WHEN** an existing `settings.toml` has no `[antidpi]` section
- **THEN** the system SHALL load successfully with `enabled = false`, queue `200`,
  an empty `strategies` list, no `hostlist_path`, and empty `domains`, and SHALL
  NOT log an error

#### Scenario: Round-trip anti-DPI settings
- **WHEN** the user sets a strategy list and hostlist path, the settings are saved,
  and the app restarts
- **THEN** the reloaded `AppSettings.antidpi` SHALL contain the same strategies and
  hostlist path alongside the same `enabled` and `queue`

#### Scenario: Forward-compatible deserialization
- **WHEN** a `settings.toml` written by a newer build contains anti-DPI fields an
  older build does not recognize, or an `[antidpi]` section lacking keys this
  build knows
- **THEN** the build SHALL load the recognized fields, default the missing ones,
  ignore unknown ones, and SHALL NOT fail startup

#### Scenario: Invalid anti-DPI values are refused
- **WHEN** a settings file or an editor mutation carries `queue = 0`, more than 16
  strategies, an empty or control-containing strategy string, or an empty or
  control-containing `hostlist_path`
- **THEN** settings validation SHALL fail with an error naming the offending value

#### Scenario: Invalid values never reach the file
- **WHEN** a save or a legacy-migration writeback would persist an invalid
  anti-DPI configuration
- **THEN** the write SHALL be refused and the existing `settings.toml` SHALL remain
  byte-identical; the loaded settings MAY still be returned so the user can repair
  them, but they SHALL NOT be written again until they validate

## ADDED Requirements

### Requirement: Preset filenames and instance lock error classification handle filesystem limits safely
Custom preset slugification SHALL cap filenames to `NAME_MAX` (255 bytes), `load_custom_presets` SHALL skip unreadable, non-UTF-8, or directory `*.json` entries without aborting other presets, and `LockGuard::acquire` SHALL map only `EWOULDBLOCK` to `InstanceError::LockHeld`.

#### Scenario: Long preset name and unreadable sibling preset
- **WHEN** a user saves a 400-byte preset name while an unreadable `broken.json` sits in `presets/`
- **THEN** the saved filename SHALL fit within 255 bytes and `load_custom_presets` SHALL still load valid presets

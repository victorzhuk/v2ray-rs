## Purpose

Defines persistence of application settings, latency snapshots, and TUN configuration to disk, including forward-compatible deserialization from older `settings.toml` and snapshot formats.

## Requirements

### Requirement: Latency snapshot includes Real Delay samples
The system SHALL extend the persisted latency snapshot (under `state_dir/`) so that each entry can carry an optional `last_real_delay_ms` value in addition to the existing TCP sample. The serialized format SHALL be forward-compatible: a snapshot written by an older build SHALL load without error, with the missing Real Delay field defaulting to `None`; a snapshot written by a newer build that contains Real Delay values SHALL be ignored by older builds without preventing startup.

#### Scenario: Read legacy snapshot without Real Delay field
- **WHEN** the app loads a `latency_snapshot.json` written by a pre-Real-Delay build
- **THEN** all entries SHALL deserialize successfully with `last_real_delay_ms = None` and SHALL NOT trigger a parse error

#### Scenario: Write and reload snapshot with Real Delay field
- **WHEN** a Real Delay probe records `412` ms for a node, the snapshot is saved, and the app restarts
- **THEN** the reloaded snapshot SHALL contain `last_real_delay_ms = 412` for that node and the TCP sample SHALL remain unchanged

#### Scenario: Atomic write semantics preserved
- **WHEN** the latency snapshot is updated with Real Delay results
- **THEN** the write SHALL use the existing atomic-write path (temp file then rename) and SHALL NOT corrupt the snapshot if the app is killed mid-write

### Requirement: Real Delay settings persistence
The system SHALL persist Real Delay user preferences in `settings.toml` as a `[real_delay]` section with keys `enabled` (bool), `test_url` (string), `timeout_ms` (u32), and `use_for_lowest_latency` (bool). When the section is missing from a previously written `settings.toml`, the system SHALL fall back to the documented defaults without prompting the user.

#### Scenario: Missing real_delay section in legacy settings
- **WHEN** an existing `settings.toml` does not contain a `[real_delay]` section
- **THEN** the system SHALL load settings successfully with `enabled = true`, `test_url = "https://www.gstatic.com/generate_204"`, `timeout_ms = 5000`, `use_for_lowest_latency = false`, and SHALL NOT log an error

#### Scenario: Round-trip Real Delay settings
- **WHEN** the user changes the Real Delay settings (e.g. test URL and timeout), they are saved, and the app restarts
- **THEN** the reloaded `AppSettings` SHALL contain the same `[real_delay]` values

### Requirement: TUN configuration persistence
The system SHALL persist TUN preferences in `settings.toml` as a `[tun]` section
containing `enabled` (bool), `interface_name` (string), `mtu` (u16), `address_v4`
(CIDR string), optional `address_v6` (CIDR string), `stack` (enum), `strict_route`
(bool), `dns_hijack` (enum), `exclude_routes` (list of CIDR strings),
`exclude_processes` (list of process-name strings), and `exclude_domains` (list of
domain-suffix strings). When the section is absent from a previously written
`settings.toml`, the system SHALL load with documented defaults (TUN disabled, all
exclusion lists empty) without prompting or erroring.

#### Scenario: Missing tun section in legacy settings
- **WHEN** an existing `settings.toml` has no `[tun]` section
- **THEN** the system SHALL load successfully with `enabled = false`, the documented field defaults, and empty `exclude_routes`, `exclude_processes`, and `exclude_domains`, and SHALL NOT log an error

#### Scenario: Round-trip TUN settings
- **WHEN** the user changes TUN settings (e.g. interface name and MTU), they are saved, and the app restarts
- **THEN** the reloaded `AppSettings` SHALL contain the same `[tun]` values

#### Scenario: Exclusion lists round-trip
- **WHEN** the user sets `exclude_processes = ["cloudflared"]` and `exclude_domains = ["example.com"]`, the settings are saved, and the app restarts
- **THEN** the reloaded `AppSettings.tun` SHALL contain the same exclusion lists alongside the existing `exclude_routes`

#### Scenario: Forward-compatible deserialization
- **WHEN** a `settings.toml` written by a newer build contains TUN fields an older build does not recognize, or a `[tun]` section written before this change that lacks `exclude_processes`/`exclude_domains`
- **THEN** the build SHALL load the recognized fields, default the missing exclusion lists to empty, ignore unknown ones, and SHALL NOT fail startup

### Requirement: Logging settings persistence
The system SHALL persist backend logging preferences in `settings.toml` as a `[logging]` section with `backend_level` (one of `error`, `warning`, `info`, `debug`) and `connection_log` (bool). When the section or a key is absent, the system SHALL load `backend_level = "warning"` and `connection_log = false` without prompting or erroring. Changing either value while connected SHALL count as a restart-relevant change.

#### Scenario: Legacy settings without the section
- **WHEN** an existing `settings.toml` has no `[logging]` section
- **THEN** settings SHALL load with `backend_level = "warning"` and `connection_log = false` and SHALL NOT log an error

#### Scenario: Round-trip
- **WHEN** the user sets the level to `debug` and turns the connection log on, and the app restarts
- **THEN** the reloaded settings SHALL contain `backend_level = "debug"` and `connection_log = true`

#### Scenario: Change while connected
- **WHEN** the user changes the backend log level while connected
- **THEN** the pending-restart indication SHALL appear as for other config-changing settings

### Requirement: Versioned TUN ownership journal
The system SHALL write `tun_session.v1.json` atomically through a pinned, verified owner-only `0700` parent directory (`O_DIRECTORY | O_NOFOLLOW` + `openat`/`renameat`, rejecting empty/relative parents). It SHALL record version, session identity, boot, network-namespace, and PID-namespace identity, controller process identity (`pid > 1 && pid <= i32::MAX` and `ppid > 1` for `parent()`), device and reservation indices, phase, observed route/rule objects, and pending addition intent. A different application run SHALL NOT resume unfinished state without recovery.

#### Scenario: Mutation is interrupted
- **WHEN** the application or helper exits after recording intent
- **THEN** pending intent SHALL survive reload and SHALL NOT be assumed complete

#### Scenario: Shared netns with separate PID namespace refuses cleanup
- **WHEN** a container shares `/proc/self/ns/net` with a different `/proc/self/ns/pid`
- **THEN** automatic cleanup SHALL refuse instead of treating the foreign PID-namespace controller as dead

#### Scenario: Controller identity changed
- **WHEN** a different application process tries to reuse unfinished recovery state
- **THEN** preparation SHALL refuse without replacing the prior journal

### Requirement: Unsafe journal reads fail closed
Journal reads SHALL be bounded, check `metadata.uid() == libc::geteuid()`, and refuse symlinks, nonregular files, permissive modes, and ownership mismatches. `controller_is_foreign_and_alive` SHALL confirm `/proc/<pid>/stat` `NotFound` via `kill(pid, 0) == ESRCH` and fail closed on ambiguous probes (such as `hidepid=2`). Unsupported versions, malformed records, epoch/PID-namespace mismatches with outstanding ownership, and failed recovery SHALL retain the original journal and refuse automatic mutation.

#### Scenario: Boot or namespace differs
- **WHEN** outstanding ownership or pending intent belongs to another boot, network namespace, or PID namespace
- **THEN** automatic mutation SHALL be refused and the journal SHALL remain intact

#### Scenario: Hidden proc entry does not mark live controller dead
- **WHEN** `/proc/<pid>/stat` returns `NotFound` while `kill(pid, 0)` does not return `ESRCH`
- **THEN** `controller_is_foreign_and_alive` SHALL return an error instead of `Ok(false)`

#### Scenario: Fresh start after a finished session from another epoch
- **WHEN** a valid journal from another boot or namespace records Complete with no resources or pending intent
- **THEN** session preparation SHALL replace the journal with a fresh session identity without changing kernel state

#### Scenario: Fresh start after an unstarted sing-box session
- **WHEN** a valid sing-box Prepared journal has no device index, reservation index, resources, or pending intent
- **THEN** session preparation SHALL replace that journal without kernel cleanup, even after a boot or namespace change

#### Scenario: Journal cannot be safely interpreted
- **WHEN** a journal is malformed or from an unsupported version
- **THEN** the system SHALL report pending recovery without deleting or overwriting it

### Requirement: Legacy recovery evidence survives migration
The legacy `tun_session.json` SHALL remain diagnostic evidence and SHALL NOT be silently converted into kernel ownership. A pending legacy record SHALL block new sessions. Operator command formatting in `legacy_recovery_pending_error` SHALL validate `iface` via `validate_tun_interface_name` before interpolating it. Rollback to an older release SHALL require verified network cleanup first.

#### Scenario: Legacy marker remains intact
- **WHEN** a legacy marker is present
- **THEN** preparation SHALL refuse and the marker SHALL remain byte-identical until explicit recovery

#### Scenario: Malicious interface name in legacy marker is not interpolated
- **WHEN** a legacy `tun_session.json` holds an invalid `iface` containing shell metacharacters
- **THEN** `legacy_recovery_pending_error` SHALL fall back to the validated requested interface instead of interpolating the untrusted string

### Requirement: Preserve generated configuration on routing load failure
When saved routing rules cannot be loaded, regeneration SHALL fail with a reported error and SHALL leave the existing generated config file byte-identical. The system SHALL NOT write the file and SHALL NOT substitute a default-empty rule set.

#### Scenario: Routing rules fail to load
- **WHEN** regeneration runs while the saved routing rules cannot be loaded
- **THEN** regeneration SHALL report the error and the existing generated config file SHALL remain byte-identical

### Requirement: Non-ASCII preset slugs, distinct non-zero ports, and serialized flushes
Non-ASCII preset names without ASCII alphanumerics SHALL use a release-stable UTF-8 hash suffix. Shared saves and runtime loads SHALL validate active settings. SOCKS and HTTP ports SHALL be distinct and nonzero. Enabled TUN SHALL validate the address families. Preferences close and ordinary quit SHALL flush pending saves immediately. Background subscription saves SHALL serialize with reloads. Payload decoding and parsing SHALL run on a blocking worker.

#### Scenario: Distinct Cyrillic preset names produce distinct files
- **WHEN** the user saves `Работа` and `Дом`, then saves one of them again after upgrading
- **THEN** the presets SHALL use distinct stable `preset-<16hex>.json` filenames
- **AND** the later save SHALL replace only the matching preset
- **AND** the suffix SHALL use a deterministic 64-bit hash of the UTF-8 bytes, not `DefaultHasher`

#### Scenario: Invalid settings cannot replace the file
- **WHEN** a save contains a zero or colliding listener port or a wrong-family address for enabled TUN
- **THEN** it SHALL report validation failure and preserve the previous file
- **AND** a manual edit introducing the same values SHALL fail runtime validation
- **AND** enabled TUN SHALL require an IPv4 CIDR in `address_v4` and an IPv6 CIDR in `address_v6` when supplied

#### Scenario: Closing Preferences or quitting flushes pending debounced edits
- **WHEN** the user closes Preferences or quits within 300 ms of editing a setting
- **THEN** pending settings SHALL be written before close or exit completes

### Requirement: Reopened Preferences preserve concurrent saves
The settings writer SHALL process Preferences submissions in submission order. It SHALL compare the expected baseline snapshotted at submission time against current settings, including during quit and restart, without mutating a shared dialog baseline inside the writer on conflict. It SHALL preserve connection history independently of dialog edits. Preferences SHALL reject NFQUEUE zero before submission. A rejected write or a failed receipt SHALL be visible and SHALL NOT be described as saved. Preferences SHALL reconcile from the latest successful receipt, not a superseded result. GTK System, Network, and TUN pages SHALL suppress edit emission during rollback and synchronize controls to reconciled values.

#### Scenario: An earlier dialog finishes saving after Preferences reopens
- **WHEN** a second dialog submits a conflicting edit from an older baseline
- **THEN** the writer SHALL keep the earlier commit and report a conflict
- **AND** the dialog SHALL reconcile to the latest saved settings and permit a retry that preserves both changes

#### Scenario: GTK Network preset rollback emits no spurious save
- **WHEN** `reconcile_settings` restores `real_delay` preset selection or System/Network/TUN fields in GTK
- **THEN** no follow-up write SHALL be emitted and all controls SHALL display the restored values

#### Scenario: Save fails or the receipt cannot be delivered
- **WHEN** the writer rejects an edit or the receipt fails
- **THEN** Preferences SHALL report the failure and SHALL NOT claim the edit was saved

#### Scenario: NFQUEUE zero
- **WHEN** the user enters an NFQUEUE number of zero
- **THEN** Preferences SHALL show a validation error and SHALL NOT submit the edit

### Requirement: Pasted subscription blobs write atomically with owner-only permissions
When saving pasted subscription or configuration-bundle content under `subscription_blobs/`, the system SHALL create and write the file atomically with owner-only `0600` permissions from file creation rather than writing with default umask permissions before changing mode.

#### Scenario: Pasted JSON bundle has mode 0600 throughout creation
- **WHEN** a user imports a subscription from pasted JSON content
- **THEN** the persisted blob under `subscription_blobs/` SHALL be written atomically with mode `0600` and SHALL NOT pass through a group-readable or world-readable state

### Requirement: Concurrent latency snapshot mutations serialize atomically
All read-modify-write updates to persisted TCP latency, Real Delay, egress, and availability SHALL share one store-level serialization lock. A transaction with no changes SHALL NOT rewrite the snapshot.

#### Scenario: Concurrent subscription latency completions preserve both results
- **WHEN** two subscription probes complete concurrently
- **THEN** the committed and in-memory snapshots SHALL retain both sets of samples

#### Scenario: Connect-time prune does not drop an in-flight probe write
- **WHEN** connection-time pruning overlaps a probe update
- **THEN** the mutations SHALL serialize in lock order without losing a sibling update

#### Scenario: Unchanged snapshot
- **WHEN** a serialized transaction produces the current snapshot unchanged
- **THEN** it SHALL complete without replacing the snapshot file

### Requirement: Custom routing preset filenames avoid slug collisions
Saving and deleting custom routing presets SHALL preserve distinct presets whose names normalize to the same ASCII slug by disambiguating colliding filenames with a deterministic hash suffix and verifying the stored preset name before overwriting or deleting a file.

#### Scenario: Distinct punctuation variants do not overwrite each other
- **WHEN** the user saves a custom preset named `"My Preset"` and then saves another custom preset named `"my-preset"`
- **THEN** both presets SHALL exist on disk and appear when custom presets are loaded, and saving `"My Preset"` again SHALL update only `"My Preset"`

#### Scenario: Deleting one colliding preset leaves the sibling intact
- **WHEN** both `"My Preset"` and `"my-preset"` are saved and the user deletes `"my-preset"`
- **THEN** `"my-preset"` SHALL be removed and `"My Preset"` SHALL remain intact on disk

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
- **WHEN** the user sets a strategy list, hostlist path, and inline domains, the settings are saved,
  and the app restarts
- **THEN** the reloaded `AppSettings.antidpi` SHALL contain the same strategies,
  hostlist path, and `domains` alongside the same `enabled` and `queue`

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

### Requirement: Outbound TCP keepalive persistence
The system SHALL persist `tcp_keepalive_secs` (`u32`, default `30`) in `settings.toml` and track it in `RuntimeConfigSnapshot`. When absent from an existing `settings.toml`, it SHALL load as `30` without error. Changing `tcp_keepalive_secs` while connected SHALL mark the active runtime configuration as requiring restart.

#### Scenario: Keepalive settings respect Linux socket limits
- **WHEN** a manually edited `tcp_keepalive_secs` exceeds 32767
- **THEN** the app SHALL load the value for correction and reject settings and backend config writes until the value is valid

#### Scenario: Legacy settings without tcp_keepalive_secs default to 30
- **WHEN** an existing `settings.toml` omits `tcp_keepalive_secs`
- **THEN** `AppSettings` SHALL load with `tcp_keepalive_secs = 30` without error

#### Scenario: Round-trip custom and disabled values
- **WHEN** the user persists `tcp_keepalive_secs = 0` or `tcp_keepalive_secs = 45` in `settings.toml` and reloads
- **THEN** the reloaded `AppSettings` SHALL preserve the exact persisted value

#### Scenario: Connected edit triggers restart-required divergence
- **WHEN** a connection is active and the user changes `tcp_keepalive_secs`
- **THEN** `RuntimeConfigSnapshot::diverges_from` SHALL return `true` and `restore_settings` SHALL restore the active session's `tcp_keepalive_secs`

### Requirement: Atomic saves distinguish rejection from durability warnings
An atomic save SHALL install a private temporary inode by rename. An error from the save SHALL mean the target was not replaced. Failure to open or sync the parent directory after replacement SHALL produce a durability warning and return success. Callers SHALL reconcile to the installed bytes. Preset migration SHALL delete legacy copies only after the replacement commits.

#### Scenario: Failure before or after rename
- **WHEN** an atomic save fails before rename or the directory sync fails after rename
- **THEN** a pre-rename failure SHALL preserve the previous target
- **AND** a post-rename sync failure SHALL preserve the installed result and report uncertain durability

#### Scenario: Legacy preset replacement fails
- **WHEN** a legacy preset's replacement does not commit
- **THEN** its legacy copies SHALL remain available

### Requirement: Legacy identity migration waits for subscription data
Settings and latency migration SHALL preserve the subscription load error. They SHALL defer index-to-ID migration until the subscription identity map loads. An unavailable map SHALL NOT erase or rewrite legacy references.

#### Scenario: Subscription data is temporarily unreadable
- **WHEN** settings and latency contain legacy subscription indices and loading subscriptions fails
- **THEN** the system SHALL report the load error and preserve the legacy references for a later migration

### Requirement: Preset filenames and instance lock error classification handle filesystem limits safely
Custom preset slugification SHALL cap filenames to `NAME_MAX` (255 bytes), `load_custom_presets` SHALL skip unreadable, non-UTF-8, or directory `*.json` entries without aborting other presets, and `LockGuard::acquire` SHALL map only `EWOULDBLOCK` to `InstanceError::LockHeld`.

#### Scenario: Long preset name and unreadable sibling preset
- **WHEN** a user saves a 400-byte preset name while an unreadable `broken.json` sits in `presets/`
- **THEN** the saved filename SHALL fit within 255 bytes and `load_custom_presets` SHALL still load valid presets

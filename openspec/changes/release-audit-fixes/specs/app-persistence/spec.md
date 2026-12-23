## ADDED Requirements

### Requirement: Atomic saves distinguish rejection from durability warnings
An atomic save SHALL set the requested mode on the temporary inode and open the parent directory before replacement. An error from the save SHALL mean the target was not replaced. A failed directory sync after replacement SHALL produce a durability warning, not a rejected save. Callers SHALL reconcile to the installed bytes. Preset migration SHALL delete legacy copies only after the replacement commits.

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

## MODIFIED Requirements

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
The settings writer SHALL process Preferences submissions in submission order. It SHALL compare the dialog's committed baseline with current settings, including during quit and restart. It SHALL preserve connection history independently of dialog edits. Preferences SHALL reject NFQUEUE zero before submission. A rejected write or a failed receipt SHALL be visible and SHALL NOT be described as saved. Preferences SHALL reconcile from the latest successful receipt, not a superseded result.

#### Scenario: An earlier dialog finishes saving after Preferences reopens
- **WHEN** a second dialog submits a conflicting edit from an older baseline
- **THEN** the writer SHALL keep the earlier commit and report a conflict
- **AND** the dialog SHALL reconcile to the latest saved settings and permit a retry that preserves both changes

#### Scenario: Save fails or the receipt cannot be delivered
- **WHEN** the writer rejects an edit or the receipt fails
- **THEN** Preferences SHALL report the failure and SHALL NOT claim the edit was saved

#### Scenario: NFQUEUE zero
- **WHEN** the user enters an NFQUEUE number of zero
- **THEN** Preferences SHALL show a validation error and SHALL NOT submit the edit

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

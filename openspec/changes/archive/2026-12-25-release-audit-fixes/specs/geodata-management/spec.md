## MODIFIED Requirements

### Requirement: Auto-update geodata
The system SHALL perform background refreshes using persisted settings and actual backend availability. A usable backend found on `PATH` SHALL qualify without a custom binary path.

#### Scenario: Startup refresh when data is missing
- **WHEN** the selected backend is usable and its geodata is missing
- **THEN** the app SHALL attempt background download and indexing without blocking startup

#### Scenario: Scheduled refresh while running
- **WHEN** `auto_update_geodata` is enabled, the interval elapses, and the selected backend is usable on `PATH`
- **THEN** the app SHALL check for updates and rebuild a missing or outdated index

### Requirement: Backend-specific geodata format
V2Fly and Xray SHALL use `geoip.dat` and `geosite.dat`. sing-box SHALL use per-tag `.srs` files in `cache_dir/geodata/rule-sets/` and remove legacy `.db` caches on refresh. Refresh SHALL stage all requested files and validate their format and nonempty contents. It SHALL publish the set together before committing matching metadata and index. Any refresh or index failure SHALL preserve the previous usable set and visible metadata.

#### Scenario: v2ray/xray geodata
- **WHEN** refresh runs for V2Fly or Xray
- **THEN** it SHALL validate and publish the `.dat` pair

#### Scenario: sing-box geodata
- **WHEN** refresh runs for sing-box
- **THEN** it SHALL validate and publish the required per-tag `.srs` set

#### Scenario: Stale .db files removed
- **WHEN** sing-box refresh finds legacy `geoip.db` or `geosite.db` cache files
- **THEN** it SHALL remove them

#### Scenario: One required file is empty or invalid
- **WHEN** a staged download fails format validation
- **THEN** none of the requested set SHALL replace the active files
- **AND** the previous index and refresh metadata SHALL remain available

#### Scenario: Complete staged set
- **WHEN** every requested file validates
- **THEN** refresh SHALL publish the set together before publishing its metadata and index

## MODIFIED Requirements

### Requirement: Backend-specific geodata format
V2Fly and Xray SHALL use `geoip.dat` and `geosite.dat`. sing-box SHALL use per-tag `.srs` files in `cache_dir/geodata/rule-sets/` and remove legacy `.db` caches on refresh. Refresh SHALL stage all requested files and validate their format and nonempty contents (pre-validating all destination paths before publishing owned temp files via `persist()`). It SHALL publish the set together before committing matching metadata and index. Any refresh or index failure SHALL preserve the previous usable set and visible metadata. `needs_update` SHALL saturate large intervals safely, `rule_sets_to_fetch` SHALL deduplicate canonical tags, and geodata/index/config directories SHALL be created with mode `0700`.

#### Scenario: v2ray/xray geodata
- **WHEN** refresh runs for V2Fly or Xray
- **THEN** it SHALL validate and publish the `.dat` pair

#### Scenario: sing-box geodata
- **WHEN** refresh runs for sing-box
- **THEN** it SHALL validate and publish the required per-tag `.srs` set

#### Scenario: Duplicate mixed-case tags fetch once
- **WHEN** `rule_sets_to_fetch` receives `["geosite-Google", "geosite-google"]`
- **THEN** it SHALL return one canonical tag entry

#### Scenario: Stale .db files removed
- **WHEN** sing-box refresh finds legacy `geoip.db` or `geosite.db` cache files
- **THEN** it SHALL remove them

#### Scenario: One required file is empty or invalid
- **WHEN** a staged download fails format validation or a target tag is invalid
- **THEN** none of the requested set SHALL replace the active files
- **AND** the previous index and refresh metadata SHALL remain available

#### Scenario: Complete staged set
- **WHEN** every requested file validates
- **THEN** refresh SHALL publish the set together before publishing its metadata and index

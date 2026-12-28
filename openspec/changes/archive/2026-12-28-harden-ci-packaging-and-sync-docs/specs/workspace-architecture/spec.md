## MODIFIED Requirements

### Requirement: Nine-crate workspace DAG and pure core state types
The workspace SHALL maintain nine crates: `core`, `tun-session`, `netctl`, `run`, `antidpi`, `subscription`, `process`, `tray`, and `ui`. Direct normal Cargo dependencies SHALL match the workspace graph below. Executing a helper SHALL NOT imply a Cargo dependency on its crate.
`netctl` SHALL depend on `core` only for tests. The `subscription` dependency on `process` supports real-delay probing. Root `Cargo.toml` SHALL NOT force `tokio` `full` onto privileged or minimal crates (`netctl`, `tray`); `subscription` and `process` SHALL omit unused/duplicate manifest entries; `ipnet` in `ui` SHALL be gated under `gtk-ui`; `gpui-kit` dev-dependencies SHALL NOT build on GTK-only or headless tests; `v2ray-rs-core` integration tests SHALL run under `cargo test -p v2ray-rs-core` without requiring `test-utils`; and CI SHALL run `--locked` per-feature Clippy and `--all-targets` checks across default, `gtk-ui`, and `--no-default-features` combinations.

#### Scenario: Direct workspace dependencies match the graph
- **WHEN** the workspace Cargo dependencies are inspected
- **THEN** the direct normal dependencies SHALL match this graph:

| Crate | Direct normal workspace dependencies |
|---|---|
| `ui` | `core`, `process`, `subscription`, `tray` |
| `subscription` | `core`, `process` |
| `process`, `tray` | `core` |
| `core`, `netctl`, `antidpi` | `tun-session` |
| `run`, `tun-session` | none |

#### Scenario: Core integration tests execute without test-utils
- **WHEN** `cargo test -p v2ray-rs-core` runs
- **THEN** `dns_suffix_heal` and `routing_rules_wildcard_roundtrip` SHALL compile and execute their tests instead of reporting 0 tests

#### Scenario: Privileged netctl avoids tokio full features
- **WHEN** Cargo resolves features for `v2ray-rs-netctl`
- **THEN** only required `tokio` features (`rt`, `macros`, `net`) SHALL be enabled, excluding `rt-multi-thread`, `fs`, `process`, and `signal`

#### Scenario: Tray crate compiles without process crate dependency
- **WHEN** the workspace dependency graph is inspected via `cargo metadata --no-deps`
- **THEN** `v2ray-rs-tray` SHALL depend on `v2ray-rs-core` and SHALL NOT list `v2ray-rs-process` as a dependency

#### Scenario: Antidpi crate stays an external binary with no reverse Cargo dependents
- **WHEN** `cargo metadata --no-deps` is inspected
- **THEN** no workspace crate SHALL list `v2ray-rs-antidpi` as a Cargo dependency

#### Scenario: Existing process imports remain compatible
- **WHEN** a downstream crate imports previously public process state or log types from `v2ray-rs-process`
- **THEN** those paths SHALL resolve to the corresponding core types without caller changes

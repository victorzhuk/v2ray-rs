## ADDED Requirements

### Requirement: Protocol and daemon crates extend the workspace without GUI dependencies
The workspace SHALL add `v2ray-rs-protocol` (`crates/protocol`) and `v2ray-rs-daemon` (`crates/daemon`, binary `v2ray-rsd`). `v2ray-rs-protocol` SHALL depend only on `v2ray-rs-core` among workspace crates. `v2ray-rs-daemon` SHALL depend only on `v2ray-rs-core`, `v2ray-rs-process`, `v2ray-rs-subscription`, and `v2ray-rs-protocol`. Neither crate SHALL depend on `v2ray-rs-tray`, `v2ray-rs-ui`, `gpui-kit`, `relm4`, `zbus`, or any privileged helper crate (`netctl`, `antidpi`, `run`).

#### Scenario: Protocol and daemon metadata contain zero GUI or helper Cargo dependencies
- **WHEN** `cargo metadata --locked --no-deps` and `cargo tree --locked -e normal` is inspected for `v2ray-rs-protocol` and `v2ray-rs-daemon`
- **THEN** `v2ray-rs-protocol` SHALL list only `v2ray-rs-core` as a workspace dependency
- **AND** `v2ray-rs-daemon` SHALL list only `v2ray-rs-core`, `v2ray-rs-process`, `v2ray-rs-subscription`, and `v2ray-rs-protocol` as workspace dependencies
- **AND** neither crate SHALL transitively pull `gpui-kit`, `relm4`, `zbus`, or `v2ray-rs-tray`

#### Scenario: Shared toolkit-free workspace store serves daemon without breaking UI
- **WHEN** `v2ray-rs-daemon` and `v2ray-rs-ui` are both compiled during the staged migration
- **THEN** `v2ray-rs-daemon` SHALL compile and pass tests in a headless environment with no display libraries
- **AND** `v2ray-rs-ui` SHALL continue compiling and passing existing tests until migrated to the daemon client

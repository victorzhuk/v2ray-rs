## ADDED Requirements

### Requirement: Headless CLI crate depends only on core and protocol
The workspace SHALL add `v2ray-rs-cli` (`crates/cli`, binary `v2ray-rsctl`) depending only on `v2ray-rs-core` and `v2ray-rs-protocol` among workspace crates. `v2ray-rs-cli` SHALL NOT depend on `v2ray-rs-process`, `v2ray-rs-subscription`, `v2ray-rs-tray`, `v2ray-rs-ui`, `v2ray-rs-daemon`, `gpui-kit`, `relm4`, or `zbus`.

#### Scenario: CLI binary builds with zero GUI or supervision dependencies
- **WHEN** `cargo metadata --no-deps` is inspected for `v2ray-rs-cli`
- **THEN** its direct workspace dependencies SHALL be strictly `v2ray-rs-core` and `v2ray-rs-protocol`
- **AND** it SHALL compile and pass tests on a headless Linux host with no X11, Wayland, fontconfig, or GTK libraries installed

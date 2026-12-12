# Tasks

## 1. Settings Model & Runtime Snapshot

- [x] 1.1 Add `tcp_keepalive_secs: u32` (`#[serde(default = "default_tcp_keepalive_secs")]`, returning `30`) to `AppSettings` in `crates/core/src/models/settings.rs` and verify TOML round-trip and legacy-omitted default unit tests pass via `cargo test -p v2ray-rs-core -- settings`
- [x] 1.2 Add `tcp_keepalive_secs: u32` to `RuntimeConfigSnapshot` in `crates/core/src/runtime_snapshot.rs` (`diverges_from`, `restore_settings`, test fixtures) and add divergence/restore unit tests verified via `cargo test -p v2ray-rs-core -- runtime_snapshot`

## 2. Config Generation Across Backends

- [x] 2.1 Emit `streamSettings.sockopt.tcpKeepAliveIdle` and `tcpKeepAliveInterval` (`(secs / 3).clamp(5, 30).min(secs)`) on all dialing outbounds (excluding `blackhole` and `dns`) in `crates/core/src/config/v2ray.rs` when `tcp_keepalive_secs > 0` (omitting both when `0`), ensuring composition with `xray.rs` TUN `mark` and `domainStrategy`, and verify `v2ray`/`xray` unit tests cover TUN on/off, Shadowsocks, detour outbounds, `freedom`, and `0` disabled via `cargo test -p v2ray-rs-core -- config::`
- [x] 2.2 Emit `tcp_keep_alive` (`"{secs}s"`) and `tcp_keep_alive_interval` (`"{interval}s"`) when `tcp_keepalive_secs > 0` and `disable_tcp_keep_alive: true` when `0` on all dialing outbounds (excluding `block`) in `crates/core/src/config/singbox.rs`, leaving `crates/core/src/config/probe.rs` untouched, and verify unit tests pass via `cargo test -p v2ray-rs-core -- singbox`
- [x] 2.3 Add `tcp_keepalive_secs` (enabled and `0`-disabled) coverage to `crates/core/tests/xray_check.rs` and `crates/core/tests/singbox_check.rs` and verify against the installed backend binaries (`xray run -test` / `sing-box check`) via `cargo test -p v2ray-rs-core --test xray_check --test singbox_check`

## 3. UI Preferences & App Wiring

- [x] 3.1 Capture `tcp_keepalive_secs: self.settings.tcp_keepalive_secs` in `RuntimeConfigSnapshot` construction (and update test helpers) in `crates/ui/src/app/mod.rs`, and add the `TCP keepalive idle (seconds)` `adw::SpinRow` (`0.0..=600.0`, step `5.0`, active for all backends) in `crates/ui/src/preferences/network.rs`; verify workspace compilation and all tests pass via `cargo check --workspace && cargo test --workspace`

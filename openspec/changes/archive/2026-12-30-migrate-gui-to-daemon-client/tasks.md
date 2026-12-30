# Tasks

## 1. Shared Thin-Client Adapter in `crates/ui`

- [x] 1.1 Update `crates/ui/Cargo.toml` to add `v2ray-rs-protocol` and remove direct `v2ray-rs-process` and `v2ray-rs-subscription` normal dependencies; add `--socket` to `crates/ui/src/cli.rs` and wire shared socket discovery from `v2ray-rs-protocol`.
- [x] 1.2 Separate GUI single-window lock (`runtime_dir/v2ray-rs-ui.lock`) from daemon lock (`runtime_dir/v2ray-rs.lock`) in `crates/ui/src/platform.rs`, keeping `org.freedesktop.Application` D-Bus activation and requiring both locks throughout confirmed offline user reset.
- [x] 1.3 Implement user-mode auto-spawn helper in `crates/ui/src/platform.rs` (try `systemctl --user start v2ray-rsd.service` for default production profile when unit exists, else spawn detached sibling `v2ray-rsd` with matching `--profile` and directory overrides; bounded readiness wait checking early child exit; never auto-spawn on explicit `--socket` or system-socket authorization denial).
- [x] 1.4 Replace in-process `WorkspaceStore`, `GeodataRefreshService`, `process::session::spawn`, and local probe execution in `crates/ui/src/desktop/` with a `DaemonBridge` consuming `v2ray_rs_protocol::DaemonClient` (RPC calls + prioritized control/log event stream + automatic bounded reconnect & state resync).

## 2. GPUI and GTK4 Frontend Wiring and Detach-on-Quit

- [x] 2.1 Wire `crates/ui/src/gpui_app/` (`live.rs`, `lifecycle.rs`, `shell.rs`, `preferences.rs`, `workflows.rs`) to `DaemonBridge`: reflect daemon connection/reconnecting state, keep conflict-checked Preferences reconciliation (`settings_conflict`), adapt TUN/anti-DPI privilege guidance for system vs user daemon mode, and ensure window close without tray retention and Quit flushes pending edits and detaches without stopping `v2ray-rsd`.
- [x] 2.2 Wire optional GTK4 frontend (`crates/ui/src/app/`, `connection.rs`, `preferences/`, `subscriptions/`, `nodes.rs`, `logs.rs`, `config_preview.rs`, `wizard.rs`) to the same `DaemonBridge` and detach-on-quit semantics, keeping `--no-default-features --features gtk-ui,geodata-fetch` compiling cleanly.
- [x] 2.3 Update tray integration (`TraySnapshot`, menu labels/gating, `SIGTERM`/`SIGINT`/`SIGHUP` GUI handler) so tray **Disconnect** sends RPC disconnect to `v2ray-rsd` while tray **Quit** and GUI termination signals flush edits and detach cleanly leaving active tunnels intact.

## 3. Verification

- [x] 3.1 Update headless `desktop/` unit tests, `crates/ui/tests/frontend_roundtrip.rs`, and GPUI/GTK workflow tests to run against an isolated `v2ray-rsd` fixture, verifying GPUI ↔ GTK4 roundtrip via daemon, external CLI state sync into GUI, user-mode auto-spawn, unauthorized system-socket refusal without fallback spawn, daemon restart reconnect, and detach-on-quit leaving the daemon session `Running`.
- [x] 3.2 Verify `cargo metadata --no-deps` confirms `v2ray-rs-ui` has zero normal dependency on `v2ray-rs-process` or `v2ray-rs-subscription`, and run bounded `cargo test --locked -p v2ray-rs-ui`, `cargo check --locked -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch`, and per-feature `cargo clippy --locked -- -D warnings`.
- [x] 3.3 Exercise both renderers in isolated headless containers with no host display, seat or input access. Verify hide versus Quit, failed saves, reset contention, manual reconnect and no duplicate mutation after lost receipts.

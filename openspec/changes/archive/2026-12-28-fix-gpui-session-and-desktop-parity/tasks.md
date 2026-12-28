# Tasks

## 1. Shared Desktop Controller and WorkspaceStore

- [x] 1.1 Fix `Desktop::admit_connect`, `stop_requested`, and `stop_effect` in `crates/ui/src/desktop/intents.rs` to clear `pending_direct_target` when queuing `deferred_connect` during `Stopping` and clear `deferred_connect` on stop; verify with unit tests in `desktop/intents.rs`.
- [x] 1.2 Fix `Desktop::finish_quit` to report `routing_save_error`, align `Desktop::runner_gate()` with `may_stop_from_tray()`, and fold `foreign_tun_owner.is_some()` into `Desktop::tray_snapshot()`; verify with unit tests in `desktop/recovery.rs` and `desktop/projection.rs`.
- [x] 1.3 Add RAII drop guard / `abandon(job)` release to `ProbeResults` in `crates/ui/src/desktop/probes.rs` so panicked or cancelled probe tasks release slots; verify with a drop-on-cancel unit test.
- [x] 1.4 Snapshot expected `AppSettings` by value at enqueue time in `WorkspaceStore::enqueue_preferences` (`crates/ui/src/workspace.rs`) without mutating shared `SettingsBaseline` on conflict, and replace `remove_if_exists` with `move_aside` in `reset_subscriptions_job` and `reset_manual_nodes_job`; verify with queued-conflict and `.corrupt` backup unit tests in `workspace.rs`.

## 2. Geodata Service and Platform Bootstrap

- [x] 2.1 Bound `GeodataRefreshService::shutdown()` wait/abort in `crates/ui/src/geodata_service.rs`, set `force_all = true` only on timer expiry/manual refresh (not `config_rx.changed()`), require `b.is_available()` and executable regular files in `resolve_backend_binary`, and skip `!sub.enabled` plus apply `canonical_rule_set_tag` in `singbox_rule_set_tags`; verify with unit tests in `geodata_service.rs`.
- [x] 2.2 Deduplicate GTK `app/bootstrap.rs` icon install, `tray_id`, `init_early_context`, and `StatusNotifierWatcher` probe through `crates/ui/src/platform.rs`, pass the queried `bus_name` as the `Properties.Get` interface parameter, and reap spawned `gtk-update-icon-cache` children; verify with unit tests for non-production profile icon lookup and D-Bus interface selection.

## 3. GPUI Session Lifecycle and Event Wiring

- [x] 3.1 Route GPUI connect/node-switch in `crates/ui/src/gpui_app/live.rs` and `shell.rs` through `Desktop::prepare_connect` and `Desktop::connection_start_result`, stopping active sessions on `SwitchNode`, keeping direct targets sole candidates, rejecting disabled/removed targets, flushing `PersistenceKind::Connect`, checking `defer_for_parked_tun`, and running `PidFile::check_and_kill_orphaned` before startup TUN recovery; verify with unit tests covering node switch while connected and missing direct target.
- [x] 3.2 Route GPUI disconnect, `TrayInput::Connect`, `TrayInput::Disconnect(gen)`, `Health`, `DnsHealth`, `EngineDegraded`, `NodePins`, `OfferSubscriptionRefresh`, and `project().notify` -> `TrayHandle::notify_state_change` through `Desktop` (never forcing `Stopping` on cleanup-pending no-op); verify with unit tests for tray disconnect generation gating, notification deduplication, and pin merging.
- [x] 3.3 Route GPUI probes through `ProbeResults` with TUN gating, `real_delay.enabled`/`supports_real_delay()` checks, and timeouts; verify with probe admission tests in `gpui_app/`.

## 4. GPUI Runtime, Theme, Subscription, and Parity Fixes

- [x] 4.1 Preserve `BUILTIN_THEMES_JSON` and re-apply `AppearanceSettings` inside a recursion-guarded `ThemeRegistry` observer in `crates/ui/src/gpui_app/theme.rs` and `live.rs`, surface `failed_files()`, and move `detect_linux_dark_fallback()` (`gsettings`), `detect_all()`, `probe_capabilities()`, D-Bus SNW checks, and reset awaits off the GPUI UI thread; verify with a theme reload test keeping all 8 built-in themes and custom theme active.
- [x] 4.2 Remove the `!helper_path.exists()` early return and unconditional `antidpi` omission in GPUI `on_grant_privileges` (`crates/ui/src/gpui_app/live.rs`), sharing `HelperAccess`, `relocation_required()`, and bypass-user helpers with GTK via `desktop/`; verify with unit tests for first-time relocating grants.
- [x] 4.3 Replace GPUI full-vector `*target = subs` writes with ID-scoped updates, merge `SubscriptionRefreshed` by `sub_id`, move `applied_revision` onto `LiveRuntime`, call `update_restart_banner` + `sync_geodata_refresh` on refresh, and surface `warm.subscriptions` / `warm.manual_nodes` errors with Reset Data actions; verify with add+fast-refresh race and corrupt-store reset tests.
- [x] 4.4 Fix GPUI `render_manual_nodes_list` cache key, `apply_probe_results` inserting `Some(ms)` into `node_real_delay`, `lifecycle.minimize_to_tray` sync on rollback/reset/discard, DNS Client Subnet IP-only placeholder + validation on enable/strategy, `ConfigPreview` calling `resolve_effective_config`, case-insensitive HTTP(S) + `validate_subscription_url` + `node.validate()` in subscription/manual-node forms, TUN V2Ray/backend/bypass gating, Anti-DPI `normalize_inline_domains`, Logs `!initialized` scroll and Copy truncation handling, and wire or delete dead `gpui_app/workflows.rs` controllers; verify with targeted unit tests for each fixed path.

## 5. GTK Correctness and Parity Fixes

- [x] 5.1 Switch GTK cleanup banner in `crates/ui/src/app/mod.rs` to Operator Recovery when `cleanup_recovery == true` (hiding the button while in flight); add `suppress_emit` guards and full control sync in GTK `preferences/{system,network,tun}.rs`; add `address_v6` to GTK `preferences/tun.rs`; filter disabled subscriptions in `via_node_choices` and use `routing_rules.runs()` in GTK `preferences/routing.rs`; verify GTK-only build and unit tests pass.

## 6. Verification

- [x] 6.1 Run `timeout 5m cargo clippy --locked -p v2ray-rs-ui --all-targets -j 2 -- -D warnings` and confirm zero warnings in default GPUI build.
- [x] 6.2 Run `timeout 5m cargo clippy --locked -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch --all-targets -j 2 -- -D warnings` and confirm zero warnings in GTK-only build.
- [x] 6.3 Run `timeout 5m cargo test --locked -p v2ray-rs-ui -j 2 -- --test-threads=4` and verify all tests pass.

## Workflow follow-up

- Archive the change after implementation, review, and verification pass.

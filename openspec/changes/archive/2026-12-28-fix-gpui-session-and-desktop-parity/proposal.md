# Proposal

## Why

The default GPUI frontend bypasses the shared `desktop/` controller in multiple lifecycle, health, persistence, and probe paths. Clicking a node while connected drops the previous `SessionHandle` without stopping it and deadlocks `tun_lifecycle.lock()`, theme watching wipes all 8 built-in themes after startup, and several shared `Desktop` and `WorkspaceStore` edge cases leave stale baselines, stranded deferred connects, or silent corrupt-store traps.

## What Changes

- Route GPUI connect, node switch, disconnect, tray actions, health/DNS/degradation/pin events, notifications, orphan reaping, pre-connect flush, and parked TUN release through the shared `desktop/` controller instead of direct session spawns and dropped handles.
- Fix shared `Desktop` state-machine defects: clear `pending_direct_target` when queuing `deferred_connect` during `Stopping`, clear `deferred_connect` on stop, report `routing_save_error` in `finish_quit()`, align `runner_gate()` with `may_stop_from_tray()`, fold `foreign_tun_owner` into `Desktop::tray_snapshot()`, and add RAII/abandon slot release to `ProbeResults`.
- Fix `WorkspaceStore`: snapshot expected `AppSettings` by value at enqueue time in `enqueue_preferences()` instead of mutating the shared `SettingsBaseline` on conflict, and preserve corrupt `subscriptions.json`/`custom_nodes.json` via `move_aside` on reset.
- Fix GPUI runtime bugs: keep built-in themes and saved custom theme selection across `ThemeRegistry::watch_dir` reloads, allow first-time relocating privilege grants when helpers do not yet exist on `/usr/local/lib/v2ray-rs`, fix subscription add/refresh clobbering and corrupt-store recovery banners, fix `GeodataRefreshService::shutdown()` hang and over-fetching on `config_rx.changed()`, tighten `resolve_backend_binary` and `singbox_rule_set_tags`, move blocking calls off the GPUI thread, and fix manual-node cache key, `node_real_delay` population, `minimize_to_tray` rollback sync, DNS Client Subnet hint/validation, `ConfigPreview` imported-profile resolution, subscription/manual-node form validation, and Logs scroll/copy bugs.
- Close GTK/GPUI parity and GTK correctness bugs: cleanup banner Operator Recovery switch, `preferences/network.rs` spurious save on rollback and System/Network/TUN rollback sync, GTK `tun.address_v6` field, disabled-subscription `via_node` filtering and `runs()` ordering in GTK routing, deduplicated `platform.rs` bootstrap helpers (fixing non-production `--install-icons` and `StatusNotifierWatcher` interface name), and wiring or removing dead `gpui_app/workflows.rs` controllers.
- Clear all default-GPUI and GTK-only dead-code compiler warnings in `crates/ui`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `workspace-architecture`: enforce enqueue-time baseline snapshotting, corrupt backup preservation on collection resets, RAII probe slot release, aligned `runner_gate()`/`may_stop_from_tray()`, and single `platform.rs` bootstrap ownership across frontends.
- `single-connection-management`: enforce `node.validate()` on URI-imported manual nodes and keep manual-node list filtering and Real Delay displays consistent with persisted state.
- `main-window`: require orphan reaping before startup recovery, full `Desktop` delegation for GPUI lifecycle/notifications/probes/subscriptions, built-in theme preservation across directory reloads, corrupt-store recovery banners, non-blocking UI threads, accurate Logs scroll/copy behavior, and Operator Recovery on unretryable cleanup banners.
- `ui-chrome`: ensure `ConfigPreview` resolves active imported profiles, `minimize_to_tray` follows committed settings across rollback/reset/discard, GTK routing shows contiguous runs and hides disabled-subscription detours, and DNS Client Subnet hints match IP-only validation.
- `tun-preferences-ui`: support first-time relocating grants when helpers are absent, expose `address_v6` in GTK TUN preferences, and share V2Ray/backend/bypass gating and Anti-DPI inline-domain normalization across frontends.
- `geodata-management`: bound `GeodataRefreshService::shutdown()`, fetch only missing `.srs` tags on config changes (reserving `force_all` for timer/manual refresh), require `is_available()` and executable regular files in `resolve_backend_binary`, and skip disabled subscriptions and non-canonical tags in `singbox_rule_set_tags`.
- `app-persistence`: preserve unreadable `subscriptions.json` and `custom_nodes.json` files as `.corrupt` backups on explicit reset, and prevent queued preference conflicts from mutating shared dialog baselines before reconciliation.

## Impact

Scoped to `crates/ui/` (with no crate dependency changes). Eliminates the critical GPUI node-switch deadlock, restores desktop notifications and built-in themes in the shipped frontend, brings both frontends back onto one `Desktop` decision layer, and prepares `crates/ui` for strict per-feature Clippy CI gates.

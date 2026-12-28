# Design: GPUI Session and Desktop Parity Fixes

## Context

`crates/ui/src/desktop/` already owns the toolkit-independent state machine tested against GTK, yet `crates/ui/src/gpui_app/live.rs` bypasses major parts of it (`prepare_connect`, `connection_start_result`, `stop_requested`, `stop_effect`, `observe_health`, `observe_dns`, `accept_degradation`, `node_pins`, `project().notify`, `defer_for_parked_tun`, `ProbeResults`), producing 47 dead-code warnings in default GPUI builds and 10 in GTK-only builds. The same audit exposed concrete bugs inside `desktop/`, `workspace.rs`, `geodata_service.rs`, `theme.rs`, and GTK preference pages.

## Goals / Non-Goals

**Goals:**
- Route every GPUI connect, switch, disconnect, tray, health, DNS, pin, notification, probe, and recovery path through `desktop::Desktop` with the same invariants GTK enforces.
- Fix the underlying shared `Desktop`, `WorkspaceStore`, and `GeodataRefreshService` defects for both frontends.
- Fix GPUI theme reload wiping, relocating first-run grant blocking, subscription race clobbering, corrupt-store traps, main-thread blocking, and verified GTK/GPUI regressions.
- Bring `crates/ui` to zero compiler warnings under both `gpui-ui` and `gtk-ui` feature builds.

**Non-Goals:**
- Redesigning the visual layout of either frontend or removing the optional GTK source frontend.
- Adding new Cargo dependencies or changing `process`/`core` public crate boundaries (unless sharing `HelperAccess` / `relocation_required` helpers inside `desktop/`).

## Decisions

### 1. Single connect/switch/stop protocol in GPUI
GPUI calls `desktop.prepare_connect(...)` before spawning any session and acts on `ConnectPreparation::{Start, SwitchNode, WaitForStop, Reject}` just like GTK. On `SwitchNode`, it stops the active session via `runner.stop()` and waits for `session_continuation` on terminal state before spawning the replacement. Direct-node connects drop fallback candidates and anchor `desktop.session_target` via `desktop.connection_start_result(...)`; if the targeted node is missing or disabled, connect fails cleanly instead of selecting another node. `TrayInput::Disconnect(generation)` forwards the snapshot generation. When `cleanup_pending == true`, `live.rs` refuses to transition into `Stopping` on a no-op `runner.stop()`.

### 2. Shared `Desktop` controller fixes
- `intents.rs`: storing `deferred_connect` during `Stopping` clears `pending_direct_target`; `stop_requested()` and `stop_effect()` clear `deferred_connect`.
- `recovery.rs`: `finish_quit()` checks `routing_save_error` alongside `settings_save_error`; `runner_gate()` delegates `may_stop` to `may_stop_from_tray()`.
- `projection.rs`: `tray_snapshot()` folds `foreign_tun_owner.is_some()` into `cleanup_pending`.
- `probes.rs`: `ProbeGuard` (or explicit `abandon(job)` on `Drop`) releases the `(source, kind)` slot if a spawned probe task panics or is aborted before calling `finish()`.

### 3. Value-captured baseline in `WorkspaceStore::enqueue_preferences`
Capture `expected: AppSettings = baseline.current()` by value at enqueue time instead of locking the shared `Arc<Mutex<AppSettings>>` inside the writer thread. On conflict, the writer returns `Err` carrying the committed snapshot without mutating the shared baseline; only the UI reconciliation handler updates the dialog baseline after updating visible widgets. `reset_subscriptions_job` and `reset_manual_nodes_job` switch from `remove_if_exists` to `move_aside` to preserve `.corrupt` backups.

### 4. Scoped GPUI subscription updates and corrupt-store recovery
Move `applied_revision` onto `LiveRuntime` so window hide/reopen preserves ordering. Replace full-vector `*target = subs` writes with scoped mutations keyed by subscription ID so concurrent edits in subscription B never clobber a committed refresh of subscription A. Merge `UiEvent::SubscriptionRefreshed` by `sub_id` and run `update_restart_banner` + `sync_geodata_refresh`. Surface `warm.subscriptions` and `warm.manual_nodes` errors with Reset Data controls matching GTK.

### 5. Theme registry preservation and non-blocking probes
Observe `ThemeRegistry` (with a re-entrancy guard) to re-insert `BUILTIN_THEMES_JSON` after every `watch_dir` reload and re-apply `AppearanceSettings`; surface `failed_files()` in Appearance preferences. Move `detect_all()`, `probe_capabilities()`, `gsettings` fallback detection, D-Bus `StatusNotifierWatcher` queries, and reset receipt awaits onto background tasks delivering `UiEvent` updates.

### 6. Bounded `GeodataRefreshService` shutdown and tag collection
Wait on `GeodataRefreshService::shutdown()` with a bounded timeout (or abort/detach the blocking download handle) so app exit never holds `InstanceLock` for 120s per file. Set `force_all = true` only on scheduled timer ticks (and manual refresh); use `force_all = false` on `config_rx.changed()`. Require `b.is_available()` and executable regular-file checks in `resolve_backend_binary`, and skip `!sub.enabled` plus apply `canonical_rule_set_tag` in `singbox_rule_set_tags`.

### 7. First-time grant relocation, form validation, and frontend parity
Remove the `!helper_path.exists()` early return in GPUI `on_grant_privileges` and pass `antidpi` path unconditionally, sharing `HelperAccess` / `relocation_required()` / bypass-user checks with GTK inside `desktop/`. Fix GTK `app/mod.rs` cleanup banner button/action for `cleanup_recovery == true`, add `suppress_emit` guards and full control syncing in GTK `preferences/{system,network,tun}.rs`, add `address_v6` to GTK `preferences/tun.rs`, filter `!sub.enabled` and use `runs()` in GTK `preferences/routing.rs`, and route GTK `app/bootstrap.rs` helpers through `platform.rs` (also fixing `StatusNotifierWatcher` interface parameter and reaping `gtk-update-icon-cache`). Wire `gpui_app/workflows.rs` controllers or remove unused duplicates.

## Risks / Trade-offs

- Switching GPUI connect/stop to full `Desktop` orchestration touches core event loops in `live.rs` and `shell.rs`; mitigate by covering node switch, queued connect + disconnect, parked TUN release, and tray disconnect with unit tests before GUI smoke checks.
- Detaching an in-flight blocking HTTP geodata download on exit avoids exit stalls while letting OS process termination reclaim the socket; atomic temp-file publish keeps the cache consistent.
- Adding `address_v6` to GTK TUN preferences and surfacing corrupt-store banners changes UI layout slightly; keep controls localized with `tr()` and within existing 640px Preferences bounds.

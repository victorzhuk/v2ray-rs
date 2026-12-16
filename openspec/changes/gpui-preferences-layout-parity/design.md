# Design

## Context

The scroll column, fixed control wrappers and long backend banners can compete for horizontal space.
Measure the rendered content bounds before and after changes. Include long unbroken paths and Effective DNS scopes.

In parallel, `render_dns_page` and `render_system_page` omit several behaviors already required by canonical specs (`dns-preferences-ui` and `diagnostic-logs`) and implemented in GTK (`crates/ui/src/preferences/dns/` and `crates/ui/src/preferences/system.rs`).

## Goals / Non-Goals

**Goals:**
- Prevent horizontal overflow across all six GPUI Preferences sections (`System`, `Network`, `Routing`, `DNS`, `TUN`, `Anti-DPI`) at window widths down to `640px`.
- Provide a single reusable layout primitive in `preferences.rs` for inline rows vs stacked/wrapping rows.
- Extract compact backend version tokens for display without altering `DetectedBackend.version` persistence or diagnostic logs.
- Bring GPUI System and DNS pages into full compliance with existing `dns-preferences-ui` and `diagnostic-logs` requirements.

**Non-Goals:**
- Changing TOML/JSON persistence formats or `v2ray-rs-core` config generation.
- Modifying the optional GTK frontend (`crates/ui/src/preferences/`).
- Reworking routing rule grouping or drag-and-drop (handled by `gpui-lists-dnd-and-filters`).

## Decisions

### 1. Flex containment and stacked setting rows
- Allow the scroll column, cards and children to shrink with `.min_w_0()`. Clipping or hiding controls fails acceptance.
- Keep `setting_row` for short single-line controls (switches, short 2-3 button groups, single compact inputs) with `flex_none()` on the control only when guaranteed narrow, and introduce a `stacked_setting_row` helper (label + subtitle on top, full-width `w_full().min_w_0().flex_wrap()` control strip underneath) for wide or multi-item controls:
  - System: `Light Theme`, `Dark Theme`, `Proxy Backend`, `Custom Binary Path`, `Config Output Directory`, `Auto-update Subscriptions`, `Auto-update Geodata`, `Backend Log Level`.
  - Network: `Auto-Resolve Strategy`, `Idle Timeout / Keepalive / WS Heartbeat`, `Test URL & Timeout`.
  - DNS: `DNS Strategy`, `Provider Presets`, `FakeIP IPv4 / IPv6 Ranges`, server/rule/host add/edit forms.
  - TUN / Anti-DPI: `Network Stack`, `DNS Hijack`, `Hostlist File Path`, multi-field rows.
- **Alternative considered:** Adding horizontal scrolling to Preferences. Rejected because settings modals should never require horizontal panning, and right-aligned switches become invisible off-screen.

### 2. Compact backend version formatter
- Add a pure helper `compact_backend_version(raw: &str) -> String` in `preferences.rs` (unit-tested for Xray, sing-box, V2Ray, and fallback strings) that extracts the first semver-like token (`\d+\.\d+(\.\d+)?` with optional leading `v` stripped, e.g., `26.11.9`, `1.14.9`, `5.53.0`).
- Display `"{label} {ver}"` on the backend button (or `"{label}"` when undetected), and show the selected backend's full detected path/version in a muted subtitle line that wraps cleanly.
- **Alternative considered:** Changing `v2ray_rs_core::backend::detect_all()` to strip version strings. Rejected because `diagnostic-logs` relies on full version strings in `backend.log` session records.

### 3. DNS protocol formatting, full protocol support, and inline editing
- Add `format_dns_protocol(DnsProtocol) -> &'static str` returning `"UDP"`, `"TCP"`, `"DoH"`, `"DoT"`, `"DoQ"`, `"H3"`.
- Keep full editing under Advanced. Preserve the primary remote and domestic summary and provider selection with confirmation.
- Track whether the optional port is explicit. Follow protocol defaults only while unset. Reject invalid input before commit.
- Show the backend detour note. Display direct for unset sing-box detour and preserve explicit xray selections.
- Present inline dialogs with Save, Cancel and focus return. Bind edits to the original entry and DNS revision.
- Invalidate drafts on provider replacement, section change or close. Reject stale saves even when an index or tag is reused.
- Validate the complete change before saving. Rename matching rule references with a server. Confirm referenced removal and remove dependent rules together.
- Fix host deletion/edit to match exact `(domain, ip)` pairs (delegating to or mirroring `PreferencesWorkflow::delete_dns_host_exact`) and reject duplicate `(domain, ip)` entries inline.
- Render backend capability notes directly from core/shared helpers (`DnsProtocol::fallback_protocol_for_backend`, `DnsServerConfig::resolves_via_proxy_private`, strategy family note for xray/v2ray, FakeIP conditional visibility for sing-box, and `use_custom_rules` gating + invalid stored DNS rule badges).
- Format `Effective DNS Summary` scopes by replacing `","` with `", "` (preserving single tokens) inside a wrapping `div().w_full().min_w_0()` so GPUI text layout wraps at word boundaries without widening the card.

### 4. System `Connection Access Log` sing-box parity
- Mirror `crates/ui/src/preferences/system.rs:106` (`connection_log_note`): when `settings.backend.backend_type == BackendType::SingBox`, disable the `Connection Access Log` switch and set its description to `"sing-box writes connection lines at the info and debug levels"`.

## Risks / Trade-offs

- [Stacked rows slightly increase vertical height of System and DNS pages] -> Mitigation: `preferences-page-scroll` already scrolls vertically; grouping compact rows keeps the vertical increase minimal while eliminating unusable horizontal clipping.
- [GPUI `Label` vs `div` text wrapping behavior] -> Mitigation: verify in GPUI tests/rendering that `div().w_full().min_w_0().child(text)` wraps `Effective DNS Summary` lines (since `gpui_kit::Label` may apply `whitespace_nowrap()` by default — inspect `gpui_kit::component::label` during implementation and use wrapping `div` text where needed).
- Exercise the production handlers with disposable settings. A passing workflow helper test cannot prove the visible Delete button uses both fields.

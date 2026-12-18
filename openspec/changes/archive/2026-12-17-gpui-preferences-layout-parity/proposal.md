# Proposal

## Why

The GPUI Preferences modal currently clips controls past the right viewport edge on the System and DNS tabs (and risks the same overflow on other sections at narrower widths), crushing labels like `Proxy Backend` to a single character per line. In addition, the GPUI System and DNS pages lag behind GTK and canonical specs on backend version formatting, DNS protocol display and editing, exact host deletion, backend capability notes, and the sing-box connection-log state.

## What Changes

- Constrain the Preferences scroll viewport, section cards, and setting rows with proper flex shrinking (`min_w_0`) and wrapping/stacking so no control overflows horizontally across all six sections (`System`, `Network`, `Routing`, `DNS`, `TUN`, `Anti-DPI`) down to the 640px minimum window width.
- Format detected backend versions in the `Proxy Backend` selector as compact version tags (e.g., `Xray 26.11.9`, `sing-box 1.14.9`, `V2Ray 5.53.0`) instead of raw multi-token version banners, and surface full details cleanly without blowing out row width.
- Fix `Light Theme`, `Dark Theme`, `Provider Presets`, `DNS Strategy`, `Backend Log Level`, and multi-input form rows so button groups wrap cleanly instead of staying on one unbounded line inside `flex_none()`.
- Format `Effective DNS Summary` scopes with wrap-friendly separators and soft text wrapping so long `geosite:*` lists stay inside the card bounds.
- Close GPUI System and DNS parity gaps with existing canonical specs:
  - Display human-readable DNS protocol labels (`UDP`, `TCP`, `DoH`, `DoT`, `DoQ`, `H3`) instead of Rust `{:?}` debug strings (`Doh`, `Udp`).
  - Expose all six `DnsProtocol` options (`UDP`, `TCP`, `DoH`, `DoT`, `DoQ`, `H3`), an optional port input (preserving `port = None` when untouched), and inline edit support for existing DNS servers, DNS rules, and static host overrides.
  - Enforce exact `(domain, ip)` matching when editing or deleting static host overrides and reject duplicate `(domain, ip)` pairs.
  - Surface backend-specific DNS notes and warnings (protocol downgrade indicator, detour applicability, private DNS via proxy warning, xray/v2ray strategy family note, FakeIP conditional visibility for sing-box, and `use_custom_rules` gating).
  - Disable the `Connection Access Log` switch in System Preferences when `sing-box` is selected and display the canonical note that sing-box logs connections at `info` and `debug` levels.

## Capabilities

### New Capabilities

### Modified Capabilities

- `ui-chrome`: Require responsive horizontal containment across all Preferences pages down to minimum window width and compact backend version labels in the System backend selector.
- `dns-preferences-ui`: Require wrap-safe DNS layout (presets, strategy, server/rule/host forms, and Effective DNS summary) and human-readable protocol labels in the GPUI Preferences surface while preserving existing DNS editor, validation, and backend-note contracts.

## Impact

- `crates/ui/src/gpui_app/preferences.rs`: Shared layout helpers (`render_preferences_modal`, `section_card`, `setting_row`), all six section renderers, compact version helper, and DNS/System controls.
- `crates/ui/src/gpui_app/shell.rs`: `ShellState` and `ShellInputs` fields for DNS server/rule/host editing and port input.
- `crates/ui/src/gpui_app/live.rs` and `crates/ui/src/gpui_app/workflows.rs`: Reuse existing DNS helpers/validators where applicable; no persistence schema or backend config format changes.
- Existing `diagnostic-logs` requirement (`Backend log verbosity is user-controlled`) is fulfilled on GPUI without changing its spec text.

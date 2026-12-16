# Tasks

## 1. Preferences Layout Containment (All 6 Sections)

- [x] 1.1 Add `.min_w_0()` containment to `preferences-page-scroll`, `section_card`, and row containers in `crates/ui/src/gpui_app/preferences.rs`, introduce a `stacked_setting_row` helper for wide/wrapping controls, and apply it across `System`, `Network`, `Routing`, `DNS`, `TUN`, and `Anti-DPI` so no control overflows horizontally at 640px width; verify with `cargo test -p v2ray-rs-ui` and a GPUI layout/render test at `640x480` asserting no control bounds exceed the viewport width.
- [x] 1.2 Add `compact_backend_version(&str) -> String` in `crates/ui/src/gpui_app/preferences.rs` to format Xray/sing-box/V2Ray detected version banners into compact tags (e.g. `Xray 26.11.9`, `sing-box 1.14.9`, `V2Ray 5.53.0`) on backend selector buttons while displaying full detected info in a wrapping muted caption; verify with unit tests covering all three backend banner formats plus fallback strings (`cargo test -p v2ray-rs-ui compact_backend_version`).

## 2. System Preferences Parity

- [x] 2.1 Update `render_system_page` in `crates/ui/src/gpui_app/preferences.rs` so `Light Theme`, `Dark Theme`, `Proxy Backend`, `Auto-update` interval rows, `Backend Log Level`, and path input rows wrap/stack cleanly, and disable the `Connection Access Log` switch with the `sing-box` info/debug note when `BackendType::SingBox` is active (matching `diagnostic-logs`); verify with unit tests covering the `sing-box` vs `xray`/`v2ray` connection-log state and `cargo check -p v2ray-rs-ui`.

## 3. DNS Preferences Layout & Functional Parity

- [x] 3.1 Add `format_dns_protocol(DnsProtocol) -> &'static str` (`UDP`/`TCP`/`DoH`/`DoT`/`DoQ`/`H3`), expose all six protocols plus an optional port `InputState` (defaulting to `protocol.default_port()` on edit and preserving `port = None` when untouched) and `default`/`direct`/`proxy` detour selector with backend applicability notes in `crates/ui/src/gpui_app/preferences.rs` and `crates/ui/src/gpui_app/shell.rs`; verify with unit tests for protocol formatting, unset-port preservation, protocol-change default port update, and sing-box detour defaulting (`cargo test -p v2ray-rs-ui dns`).
- [x] 3.2 Add inline edit support for existing DNS servers, DNS rules, and static host overrides (clearing edit state on modal close/tab switch), enforce exact `(domain, ip)` matching with duplicate rejection on host edit/delete, and render backend capability notes/warnings (protocol downgrade indicator, private DNS via proxy warning, xray/v2ray strategy family note, FakeIP sing-box conditional visibility, `use_custom_rules` gating, and invalid stored DNS rule error subtitles); verify with unit tests covering exact host pair delete/edit, duplicate rejection, private DNS warning, downgrade indicator, and invalid rule badging (`cargo test -p v2ray-rs-ui`).
- [x] 3.3 Format `Effective DNS Summary` scope lists with wrap-friendly `", "` separators inside wrapping `min_w_0()` text containers and wrap `Provider Presets` and all DNS forms within card bounds; verify with unit tests for scope formatting and a narrow-width GPUI render test confirming all DNS switches and Add/Save buttons stay inside the viewport (`cargo test -p v2ray-rs-ui`).

- [x] 3.4 Exercise GPUI through the actual buttons with a disposable profile. Verify exact host deletion after reload, duplicate rejection, stale drafts, tag rename, referenced deletion and provider cancellation. Verify focus return and unchanged settings after rejection.
- [x] 3.5 Check the primary and Advanced sections. Exercise all matcher types, protocol changes with explicit and unset ports, xray detour retention and Effective DNS refresh after routing edits.

## 4. Workspace Verification

- [x] 4.1 Render all six sections in English and Russian at 640x480 and a wider size. Scroll vertically and exercise each action by keyboard and pointer. Record bounds and frames with long paths, banners and scopes.
  - Evidence: headless `gpui_kit::test` bounds for EN and RU at 640x480 and 1280x800, key activation per section, pointer clicks on below-fold controls, long Effective DNS values at 640x480 and 1280x720. Real-window frames (English) at `/var/tmp/v2ray-rs-gui-evidence/`: section tops at 640x480 and 1280x720, scroll positions at 640x480 after the keyboard scroll fix. Russian and scrolled 1280x720 coverage is headless bounds only.
- [x] 4.2 Run `cargo test --workspace` and `cargo clippy --workspace --all-targets` and verify all existing and new tests pass with zero warnings. Bound each command to 20 minutes, two build jobs and two test threads.

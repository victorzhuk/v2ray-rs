# Proposal

## Why

The `v2ray-rs-subscription` and `v2ray-rs-tray` crates have verified security, resource-exhaustion, and correctness bugs: `tcp_ping` leaks blocking `getaddrinfo` threads on Tokio's blocking pool and head-of-line blocks behind timeouts; `parse_json_subscription` has no early element cap and clones `routing`/`dns` `Value`s per element; VLESS, VMess, and JSON import silently downgrade unrecognized `security`/`tls` values to plaintext; Xray rule import uses a denylist that widens `sourceIP`/`localIP`/`localPort`/`process`/`vlessRoute`; imported DNS `hosts` allow hijacking `localhost`; ambient env proxies interact badly with `PublicTargetsResolver`; `ObservatoryError` leaks `tonic` types via public `From` impls; omitted probe indices burn the full observatory polling deadline; and `Notifier` drops rapid transitions while spawning unbounded threads and HTML-escaping plain-text summaries.

## What Changes

- Bound DNS resolution and replace `buffered` with indexed `buffer_unordered` in `crates/subscription/src/ping.rs` so stalled `getaddrinfo` calls across 4,096-node subscriptions cannot exhaust Tokio's 512-thread blocking pool.
- Enforce early element/node caps during JSON bundle parsing in `crates/subscription/src/json_import.rs`, stop cloning `routing`/`dns` per element, require config objects before bundle mode, and avoid double base64 decoding.
- Reject unrecognized `security`/`tls` values across VLESS, VMess, and JSON import (fail-closed TLS); preserve Trojan passwords containing `:`; filter empty optional strings (`sni`, `host`, `fp`/`fingerprint`, `scy`, `pbk`, `sid`, `spx`, `ps`); parse string/checked `u32` `alterId`; enforce `ProxyNode::validate()` inside `pub fn parse_uri()`; share a whitespace/padding-tolerant base64 decoder; reject SIP002 `?plugin=`; and read object-form DNS `port` in `map_dns_config`.
- Switch `unsupported_rule_match` in `json_import.rs` to an allowlist of supported Xray rule keys and reject non-string `type`; reject `host_is_private_or_local(domain)` for imported `dns.hosts` keys.
- Fix `fetch.rs` and `manager.rs`: map `e.is_redirect()` to `InvalidUrl`, add non-transient `ResponseTooLarge`/`InvalidEncoding` errors, check `data.len().saturating_add(chunk.len())` before extending, map mid-stream timeout to `Timeout`, configure `.no_proxy()` on `SubscriptionService` (eliminating env-proxy SSRF bypass and misattributed `PrivateTargetRejected` errors) and format `PrivateTargetRejected` from its own `.host` field, add remaining RFC 6890 non-global ranges (`fec0::/10`, `2001::/32`, `100::/64`, `2001:2::/48`, `192.0.0.0/24`), and share a process-wide default refresh semaphore.
- Replace public `impl From<tonic::...>` on `ObservatoryError` (`observatory.rs`) with `pub(crate)` converters (and remove/wire unused `Timeout`). Pre-mark omitted probe indices as settled in `observatory_delays`, skip Clash API requests for omitted indices in `singbox_delays`, and surface Clash API failure diagnostics.
- Fix `crates/tray/`: replace `Notifier`'s 2s suppression + unbounded `std::thread::spawn` with a dedicated worker thread + bounded queue (cap 8) + D-Bus timeout; escape markup only on `body` (not `summary`); initialize `AppTray` from `snapshot_rx.borrow_and_update().clone()`; add `Drop` on `TrayHandle`; exit `spawn_listener` when `handle.update` returns `None`; escape HTML in `ToolTip.description`; demultiply `resvg` premultiplied RGBA to straight ARGB32; and add unit tests for all 3 embedded SVGs.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `subscription-import`: reject unknown `security`/`tls` across VLESS, VMess, and JSON import, enforce `ProxyNode::validate()` in `parse_uri()`, and extend `ip_is_private_or_local` with remaining RFC 6890 non-global ranges.
- `subscription-update`: classify redirects, oversized bodies, and invalid UTF-8 as non-transient; enforce `.no_proxy()` on `SubscriptionService`; cap JSON bundle elements early; allowlist Xray rule keys; block local `dns.hosts` domains; fix Trojan `:`, empty string fields, `alterId`, base64, `?plugin=`, and DNS `port`; and share a process-wide refresh semaphore.
- `background-latency-testing`: prevent stalled `getaddrinfo` lookups from exhausting Tokio's blocking pool and eliminate head-of-line blocking in `ping_nodes`.
- `observatory-real-delay`: pre-mark omitted probe indices as settled so mixed batches return immediately instead of waiting for the full deadline.
- `real-delay-latency-test`: skip Clash API requests for omitted indices in `singbox_delays` and surface total Clash API failure diagnostics.
- `system-tray`: deliver rapid transitions cleanly via a bounded worker queue without dropping inside 2s, keep `summary` unescaped, escape HTML in `ToolTip.description`, initialize `AppTray` from the live watch snapshot, add `TrayHandle` `Drop`, stop listener on closed handle, and demultiply ARGB32 icon pixmaps.
- `workspace-architecture`: remove public `From<tonic::...>` impls from `ObservatoryError`.

## Impact

Scoped to `crates/subscription/` and `crates/tray/` (no new Cargo dependencies). Removes silent TLS downgrade, DoS, SSRF-proxy, rule-widening, `localhost`-hijack, `tonic` API leak, and tray notification/icon bugs.

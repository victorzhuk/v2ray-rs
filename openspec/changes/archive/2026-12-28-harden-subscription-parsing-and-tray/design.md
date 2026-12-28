# Design: Subscription Parsing and Tray Hardening

## Context

`crates/subscription/` handles untrusted remote/local payloads, DNS/TCP probes, and backend probe APIs. `crates/tray/` manages StatusNotifierItem rendering and desktop notifications. Audit findings revealed concrete gaps in TLS fail-closed handling, JSON DoS/rule-widening/hosts validation, `tcp_ping` blocking-pool exhaustion, ambient env proxy interaction, `tonic` trait-impl leakage, omitted-index observatory timeouts, and tray notification dropping/premultiplied icon rendering.

## Goals / Non-Goals

**Goals:**
- Ensure every URI and JSON import path fails closed on unrecognized TLS/security settings, unknown rule keys, local `dns.hosts` keys, and oversized JSON arrays.
- Prevent `tcp_ping` and `Notifier` from exhausting OS or Tokio blocking threads.
- Keep `v2ray-rs-subscription`'s public API free of `tonic` types and keep `sing-box`/observatory probes accurate and prompt on mixed batches.
- Fix tray initialization, shutdown, tooltip escaping, unescaped summary text, and straight-ARGB32 icon rendering.

**Non-Goals:**
- Adding a full DNS library dependency to `v2ray-rs-subscription` (use dedicated bounded DNS permits / per-batch hostname deduplication or isolated resolver threads).
- Adding sing-box JSON config bundle import (keep docs/detection aligned with V2Ray/Xray JSON bundle support).

## Decisions

### 1. Bounded DNS and non-HoL `ping_nodes`
Hold a dedicated bounded DNS concurrency permit (separate from the connect-timeout future) until blocking `getaddrinfo` actually returns, and deduplicate hostname lookups per batch so a 4,096-node subscription pointing at blackholed domains cannot spawn 50 stuck Tokio blocking threads every 5s. Replace `.buffered(MAX_CONCURRENT_PINGS)` with indexed `.buffer_unordered(MAX_CONCURRENT_PINGS)` returning results in input order.

### 2. Fail-closed parsing and JSON bundle caps
- Share a single helper checking `security`/`tls` case-insensitively: accept only `tls`, `reality`, `none`, or empty/absent; reject anything else across VLESS, VMess, and JSON import.
- Cap JSON bundle element count during parsing (stopping before cloning or validating past `MAX_SUBSCRIPTION_NODES` / `MAX_SUBSCRIPTION_LINES`), compare `Option<&Value>` references instead of cloning `routing`/`dns` per element, verify array elements are config objects before committing to bundle mode, and reuse one base64-decode pass across detection and URI decoding.
- Switch `unsupported_rule_match` to an allowlist (`type`, `outboundTag`, `domain`, `ip`, `protocol`, `port`, `network`, benign metadata like `ruleTag`/`enabled`) and require `type` to be a string when present.
- Reject `host_is_private_or_local(domain)` for imported `dns.hosts` keys.
- In `parser.rs`, join `username` and `password` with `:` for Trojan passwords, filter empty optional string fields (`sni`, `host`, `fp`/`fingerprint`, `scy`, `pbk`, `sid`, `spx`, `ps`), parse string/int `alterId` via `u32::try_from`, call `node.validate()` inside `parse_uri()`, reject non-empty `?plugin=` in `parse_ss`, read `server.get("port")` in `map_dns_config`, and share a whitespace/padding-tolerant base64 helper.

### 3. `fetch.rs` classification and `.no_proxy()` policy
- Map `e.is_redirect()` to `FetchError::InvalidUrl`, add non-transient `ResponseTooLarge` and `InvalidEncoding` variants, check `data.len().saturating_add(chunk.len()) as u64 > MAX_SUBSCRIPTION_SIZE` before extending, and map mid-stream timeouts to `FetchError::Timeout`.
- Configure `.no_proxy()` on `SubscriptionService`'s production client so ambient `HTTP_PROXY`/`ALL_PROXY` cannot bypass `PublicTargetsResolver` or misattribute proxy hostname rejections to the subscription URL; also format `PrivateTargetRejected` errors using its own `.host` field.
- Add `fec0::/10`, `2001::/32`, `100::/64`, `2001:2::/48`, and `192.0.0.0/24` to `ip_is_private_or_local`.
- Share a process-wide default refresh semaphore in `SubscriptionService` (matching `PING_GATE`).

### 4. Observatory API isolation and omitted-index settling
Replace `pub impl From<tonic::transport::Error>` / `From<tonic::Status>` with `pub(crate)` conversion functions, and remove or wire `ObservatoryError::Timeout`. Pre-set `settled[idx] = true` for indices absent from `config["outbounds"]` in `observatory_delays` and skip Clash API calls for omitted indices in `singbox_delays`; return a diagnostic string when Clash API client creation or all API requests fail.

### 5. Dedicated `Notifier` worker and `TrayHandle` lifecycle
Replace `Notifier`'s 2s suppression + `std::thread::spawn` with one dedicated worker thread reading from a bounded queue (capacity 8) with a D-Bus call timeout; escape `&`, `<`, `>` only on `body` (leaving plain-text `summary` unescaped). Initialize `AppTray` from `snapshot_rx.borrow_and_update().clone()`, add `Drop` on `TrayHandle` (stopping notifier, aborting listener, shutting down handle), exit `spawn_listener` when `handle.update` returns `None`, escape HTML in `ToolTip.description`, convert `resvg::tiny_skia::Pixmap` pixels with `demultiply()` to straight ARGB32, and add unit tests asserting all 3 embedded SVGs produce non-empty 22×22 icons.

## Risks / Trade-offs

- Calling `.no_proxy()` on `SubscriptionService` means direct subscription fetches ignore ambient `HTTP_PROXY`/`HTTPS_PROXY` env vars; this enforces the SSRF policy consistently and avoids broken hostname-proxy lookups.
- Tightening `security`/`tls` parsing rejects malformed/unknown schemes such as `security=xtls` rather than silently downgrading to plaintext; users importing broken nodes see explicit skip warnings.
- Bounding `Notifier`'s queue to 8 drops only under sustained daemon hangs beyond 8 rapid transitions while preventing unbounded thread creation.

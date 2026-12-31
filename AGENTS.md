# AGENTS.md

This file provides guidance to coding agents working in this repository.

## What This Is

A Linux desktop GUI and a headless daemon for v2ray/xray/sing-box CLI proxy tools. They manage subscriptions, generate config files, and coordinate backend lifecycle. The system-installed CLI binaries implement the proxy protocols.

`v2ray-rs` is the desktop client (GPUI by default, GTK4/Relm4 optional). `v2ray-rsctl` is the CLI client. Both control `v2ray-rsd` over a Unix socket. Quit detaches the GUI. Disconnect stops the session.

The workspace has 12 crates: core, subscription, process, protocol, daemon, cli, netctl, tray, ui, run, tun-session, antidpi.

## Commands

```bash
cargo check                              # type-check the workspace
cargo build                              # build all crates
cargo test --workspace                   # run all tests
cargo test -p v2ray-rs-core              # test only the core crate
cargo test -p v2ray-rs-subscription      # test only the subscription crate
cargo test -p v2ray-rs-process           # test only the process crate
cargo test -p v2ray-rs-cli                # test only the CLI crate
cargo test -p v2ray-rs-core -- test_name # run a single test by name
cargo check -p v2ray-rs-protocol -p v2ray-rs-daemon
timeout 5m cargo test -j 4 -p v2ray-rs-protocol -- --test-threads=4
timeout 5m cargo test -j 4 -p v2ray-rs-daemon -- --test-threads=4
make build-protocol build-daemon build-cli # build release targets
make test-protocol test-daemon test-cli   # test the IPC, daemon, and CLI crates
make test-services                       # validate service assets
```

## Architecture

The [crate dependency graph](docs/ARCHITECTURE.md#crate-dependency-graph) lists Cargo dependencies. Runtime subprocesses are not Cargo dependencies. `process` launches the backend, `v2ray-rs-netctl`, and `v2ray-rs-antidpi`. The UI launches `v2ray-rs-run` for the TUN bypass action.

`ui::desktop` is the shared GPUI and GTK adapter. `Desktop` projects committed daemon state. `ServiceRunner` and `DaemonBridge` send requests and receive events through `protocol::DaemonClient`. The adapter does not own the workspace writer or supervise backends.

Rust workspace crates:

### `crates/core` (`v2ray-rs-core`)

Workspace dep: `v2ray-rs-tun-session`. `build.rs` compiles `proto/v2ray_geoip.proto` and `proto/v2ray_geosite.proto` via `prost-build` (requires `protoc`). Feature: `default = ["geodata-fetch"]` (`dep:reqwest`).

Production modules (`src/lib.rs`):

- **`models/`** (production) — Domain types organized by concern:
  - `antidpi.rs` — `AntiDpiConfig` (enabled, queue, strategies, hostlist_path, domains) with wire compat, bounds (`MAX_ANTIDPI_STRATEGIES = 16`, `MAX_ANTIDPI_STRATEGY_LEN = 512`), and standalone domain validation.
  - `dns.rs` — `DnsConfig` (enabled, strategy, servers, rules, fakeip, disable_cache, client_subnet, hosts, use_custom_rules). `DnsServerConfig` (tag, protocol, address, port, detour). `DnsProtocol` enum (UDP/TCP/DoH/DoT/DoQ/H3) with `server_address()` and `default_port()`. `DnsStrategy` (PreferIpv4/PreferIpv6/Ipv4Only/Ipv6Only). `DnsRule`, `DnsRuleMatch`, `FakeIpConfig`, `HostOverride`. `builtin_dns_presets()`. `DnsConfigWire` for backward-compat migration.
  - `imported_profile.rs` — `ImportedProfile` (imported routing rules + optional DNS config) and `resolve_effective_config()` for per-subscription profile overrides.
  - `inline_domains.rs` — Standalone inline domain-list normalization and validation shared by `core`, `antidpi`, and `main`.
  - `manual_node.rs` — `ManualNode` user-defined proxy node model.
  - `presets.rs` — `Preset` struct and `builtin_presets()` (RU Bypass, CN Direct, Proxy Popular, Block Ads).
  - `proxy.rs` — `ProxyNode` enum (Vless/Vmess/Shadowsocks/Trojan) with per-protocol config structs and transport/TLS settings. Uses `#[serde(tag = "protocol")]` for tagged serialization.
  - `resolve.rs` — `AutoResolveStrategy` enum (`ListOrder`, `LowestLatency`, `Random`, `LastSuccessful`), `ConnectionNodeRef` (`Subscription` or `Manual`), `ConnectionMetadata`, `EgressSample`, `LastSuccessMetadata`, `LatencySample`, `VerdictRecord`.
  - `routing.rs` — `RoutingRuleSet` with ordered `RoutingRule`s. Match conditions: GeoIP, GeoSite, Domain, DomainKeyword, DomainFull, IP CIDR, Protocol, Port, Network. Actions: Proxy/Direct/Block. Supports `group` and `via_node` detours. CRUD with validation: `add_validated()`, `add_at()`, `edit_rule()`, `remove()`, `move_rule()`, `apply_preset()`.
  - `settings.rs` — `AppSettings` with `backend: BackendConfig`, proxy ports (`socks_port`, `http_port`), `listen_address` (default `127.0.0.1`, validated via `AppSettings::validate_listen_address`), `idle_timeout_secs`, `ws_heartbeat_secs`, `tcp_keepalive_secs`, `auto_resolve_strategy`, `last_success`, subscription/geodata auto-update toggles and intervals, `language`, `minimize_to_tray`, `notifications_enabled`, `onboarding_complete`, `dns`, `tun`, `real_delay: RealDelaySettings`, `health_check: HealthCheckSettings`, `logging: LoggingSettings`, `antidpi: AntiDpiConfig`, and `appearance: AppearanceSettings`. Serializes to TOML.
  - `subscription.rs` — `Subscription` and `SubscriptionSource` (URL or file). Subscriptions own a `Vec<SubscriptionNode>` where each node can be individually enabled/disabled, renamed, latency-checked, and paired with an optional `ImportedProfile`.
  - `tun.rs` — `TunConfig` (enabled, interface_name, mtu, address_v4, address_v6, stack, strict_route, dns_hijack, exclude_routes, exclude_processes, exclude_domains) with `validate()` and `TunConfigWire`. `TunStack` (System/Gvisor/Mixed), `DnsHijackMode` (Hijack/Native/Disabled), and `MAX_EXCLUDE_ROUTES = 256`.
  - `validation.rs` — `ValidationError` enum and validators for country codes (ISO 3166-1 + GeoIP tags like GOOGLE/NETFLIX), IP CIDR, domain patterns/keywords/full domains, GeoSite categories, TUN parameters, ports, listen address, and anti-DPI config.

- **`persistence/`** (production) — `mod.rs`, `latency.rs`, `manual_nodes.rs`, `presets.rs`, `routing.rs`, `settings.rs`, `subscriptions.rs`, `tun_session.rs`. XDG-compliant file storage via `directories`. Settings in TOML (`<config_dir>/settings.toml`), subscriptions (`subscriptions.json`), JSON config bundles under `data_dir/subscriptions/` (`AppPaths::subscription_blobs_dir()`), manual nodes, routing rules, custom presets (`data_dir/presets/`), and latency snapshot (`state_dir/latency_snapshot.json`). TUN ownership journal (`tun_session.v1.json`) is persisted in `tun_session.rs`. Uses atomic writes via `tempfile::NamedTempFile` + persist. Directories created with `0o700`. `AppProfile` (`Production`, `Development`, `Test`, `Custom`) in `profile.rs` isolates qualifiers (`v2ray-rs`, `v2ray-rs-dev`, `v2ray-rs-test`, `v2ray-rs-<name>`). `AppPaths::for_profile_in()` is public; `AppPaths::from_paths()` is `#[deprecated(since = "0.6.0")]` and public (not cfg-gated); `AppPaths::test_paths()` is `#[cfg(test)]`.

- **`config/`** (production) — Backend config generation:
  - `mod.rs` — `ConfigGenerator` trait, `ResolvedNodeSet`, `ConfigError`, `generator_for(backend)`.
  - `common.rs` — Shared outbound/routing/TLS/transport helpers (not test fixtures).
  - `dns_plan.rs` — `ResolvedDnsPlan` resolving protocol downgrades, bootstrap domains, hosts, and split-horizon detours once.
  - `effective_dns.rs` — `EffectiveDns` / `effective_dns()` computing effective servers, rules, hosts, and source notes for UI and generators.
  - `probe.rs` — Probe config generators (`V2rayProbeGenerator`, `XrayProbeGenerator`, `SingboxProbeGenerator`), free loopback port picking, Clash API secret generation.
  - `redact.rs` — `redact_json()` for safe config preview.
  - `singbox.rs`, `v2ray.rs`, `xray.rs` — Per-backend `ConfigGenerator` implementations (including `XRAY_TUN_FWMARK` and sing-box `apply_connected_subnets()`).
  - `writer.rs` — `ConfigWriter` and `validate_runtime_inputs()`. Atomic-writes JSON output (`<runtime_dir>/generated/{v2ray,xray,sing-box}.json` or `settings.backend.config_output_dir`).
  - Test-only (`#[cfg(test)]`): `test_fixtures.rs`.

- Top-level production modules: `ansi.rs` (`strip_ansi`), `backend.rs` (detect/validate v2ray/xray/sing-box binaries + install guidance), `cli.rs` (`CliPaths`), `fs.rs` (`atomic_write`), `geo_probe.rs` (builtin availability service checks, `AvailabilityVerdict`), `geodata.rs` (`GeodataManager`: `.dat` for v2ray/xray, per-tag `.srs` for sing-box), `geodata_index.rs` (`GeodataIndexManager` over `.dat`/`.srs`), `instance.rs` (`InstanceLock`, `InstanceStamp`, `check_compatibility`, `CURRENT_SCHEMA_VERSION = 1`), `log_buffer.rs` (circular `LogBuffer`, 10K lines max), `profile.rs` (`AppProfile`), `resolve.rs` (`ConnectionPlanner`, `ConnectionCandidate`, `LatencySnapshot`), `rotating_log.rs` (`RotatingFileWriter`, 5 MiB threshold, 3 rotated generations `.1`–`.3`), `routing_manager.rs` (`RoutingManager`), `runtime_snapshot.rs` (`RuntimeConfigSnapshot`), `state.rs` (pure `ProcessState`, `ProcessEvent`, `TransitionError`).
- `workspace.rs` (`workspace` feature) — `WorkspaceStore` owns revisioned workspace snapshots and serializes persistence on a background writer thread. `SettingsBaseline` detects stale edits.
- `geodata_service.rs` and `failure_streak.rs` — Shared geodata refresh logic and consecutive-failure tracking.

- Integration tests (`tests/`): `dns_suffix_heal.rs`, `domain_keyword_validation.rs`, `routing_rules_wildcard_roundtrip.rs`, `singbox_check.rs`, `xray_check.rs`.

### `crates/subscription` (`v2ray-rs-subscription`)

Normal deps: `v2ray-rs-core`, `v2ray-rs-process` (`ProbeError`, `ProbeRunner` used by `real_delay.rs`). Feature: `test-utils = []`.

Production modules (`src/lib.rs`):

- `fetch.rs` — HTTP fetching (reqwest with rustls-tls, 30s connect / 60s total timeout, redirect cap 10, public-target SSRF policy via `PublicTargetsResolver`) and local file reading (`decode_subscription_content()`).
- `health_probe.rs` — `HttpHealthProber` implementing `v2ray-rs-process::session::HealthProber` for end-to-end `https://` health probes over the local proxy (`reqwest` + `rustls`, no redirects, `.no_proxy()`).
- `json_import.rs` — Parses full v2ray/xray/sing-box JSON config bundles as subscriptions, extracting `ProxyNode`s and `ImportedProfile` routing/DNS settings.
- `manager.rs` — `SubscriptionService` driving refreshes with a 4-request concurrency cap and shared public-target DNS/connect client.
- `observatory.rs` — Queries running backends for Real Delay / availability probes: v2ray/xray via gRPC `ObservatoryService` protobufs, sing-box via its Clash API (`/proxies/{name}/delay`).
- `parser.rs` — Parses proxy URIs (`vless://`, `vmess://`, `ss://`, `trojan://`) into `ProxyNode` variants.
- `ping.rs` — TCP connect latency testing (`tcp_ping()` 5s timeout; `ping_nodes()` bounded by 50-permit process-wide gate).
- `real_delay.rs` — `measure_real_delay()` driving ephemeral backend probes through `v2ray_rs_process::ProbeRunner`.
- `update.rs` — `reconcile_nodes()` merging fetched nodes against stored ones (preserving enable flags and renames; `MAX_SUBSCRIPTION_NODES = 4096`).

Integration tests (`tests/`): `e2e.rs`, `json_import.rs`, `node_cap.rs`, `observatory_interop.rs`, `ssrf_public_targets.rs`. Examples (`examples/`): `repro_ab.rs`, `repro_geo.rs`.

### `crates/process` (`v2ray-rs-process`)

Normal deps: `v2ray-rs-core`, `tokio`, `nix`, `thiserror`, `log`, `libc`. Dev-deps: `tokio` (`test-util`, `rt-multi-thread`). Features: `test-utils = []`, `privileged-tests = []`.

Production modules (`src/`):

- `antidpi.rs` — External `v2ray-rs-antidpi` helper lifecycle (`AntiDpiRuntime`, `antidpi_path`, `install-rules`, long-lived engine child, `remove-rules`).
- `manager/` — Production: `mod.rs` (`ProcessManager`, `StopReason`, crash recovery `2s * crashes_in_window`, max 3 crashes per 60s), `lifecycle.rs` (spawn, version/config check, SIGTERM → 5s → SIGKILL, crash restart loop), `logs.rs` (async line readers into `LogBuffer` + `RotatingFileWriter` + channel), `tun.rs` (TUN + anti-DPI startup/teardown orchestration). Test-only (`#[cfg(test)]`): `tests.rs`.
- `pid.rs` — `PidFile`, `PinnedProcess`, `confirm_exit_by_pidfd`, and `check_and_kill_orphaned()`.
- `privilege/` — Production: `mod.rs`, `grant.rs`, `probes.rs`, `verify.rs` (capability probes via `getcap`, single `pkexec` elevation, safety/identity/ACL verification, `nosuid` detection). Test-only (`#[cfg(test)]`): `tests.rs`.
- `probe.rs` — `ProbeRunner` spawning temporary backend instances for Real Delay and availability probes.
- `preflight.rs` and `tun_recovery.rs` — Shared connect prerequisite checks and TUN journal recovery for the desktop and daemon.
- `session/` — Headless connection supervisor. Production: `mod.rs` (`spawn`, `SessionRequest`, `SessionHandle`, `SessionEvent`, reliable control lane + bounded lossy log lane `LOG_LANE_CAPACITY = 32`), `backend_warning.rs` (warning/fatal pattern matching), `builders.rs` (TUN/anti-DPI runtime builders, hostname DNS pinning), `cleanup.rs` (`stop_or_park`, `finish_or_retry_cleanup`), `health.rs` (proxy reachability + DNS failure window), `probe.rs` (injectable `HealthProber` seam and plain HTTP fallback), `supervisor.rs` (coalesced host-tools lookup + candidate failover loop). Test-only (`#[cfg(test)]`): `tests.rs`.
- `spawn.rs` — `spawn_with_etxtbsy_retry` (overlayfs/Docker race) and `read_bounded_line`.
- `state.rs` — `StateManager` wrapping core state types with a `tokio::broadcast` channel for `ProcessEvent`; re-exports `ProcessState`, `ProcessEvent`, `TransitionError`, and `LogBuffer`/`LogLine`.
- `tun.rs` — `TunRuntime`, `helper_access()`, `connected_subnets()`, `wait_for_device()`, `xray_up`/`xray_down`/`reserve`/`recover`, binary resolution (`pick_bin()`, `RELOCATE_DIR = /usr/local/lib/v2ray-rs`, `BYPASS_USER = v2ray-rs-bypass`).

Test-only exports (`#[cfg(any(test, feature = "test-utils"))]`): `manager::HostProbe`, `session::spawn_configured`. Integration tests (`tests/`): `lifecycle.rs`, `singbox_routing.rs`.

### `crates/protocol` (`v2ray-rs-protocol`)

Owns the versioned daemon IPC contract: JSON frames, requests, responses, events, log batches, and workspace snapshot assembly. It also provides socket discovery, identity checks, and client helpers. `client.rs` hosts `DaemonClient`: `connect()` runs the `hello` handshake (`HELLO_TIMEOUT`, 10 s), verifies the daemon identity, and binds the `SO_PEERCRED` peer UID to the hello (user mode: the effective UID; system mode: root, or a non-root owner of `/run/v2ray-rs/v2ray-rsd.sock` whose `/run`, `/run/v2ray-rs`, and socket ownership and mode are safe). Typed calls run under `DEFAULT_RPC_TIMEOUT` (10 s) or an explicit timeout. `subscribe_snapshot()`, `next_event()`, `next_log()`, and `take_dropped_logs()` serve the event and log lanes. `boundary_error()` marks the connection unusable after any non-remote failure, so a later call fails before writing. Integration tests (`tests/`): `client.rs`, `protocol.rs`, `snapshot.rs`.

### `crates/daemon` (`v2ray-rs-daemon`)

`v2ray-rsd` serves authorized IPC clients over a Unix socket in user or system mode. The daemon owns workspace mutations, backend sessions, and background refreshes for its workspace. It uses core for persistence and process for backend supervision. `rpc.rs` also serves the CLI-only requests: `subscription_refresh` (fetch outside the mutation lock, commit under it), `manual_node_import` (daemon-side `parse_uri`; errors never echo URI text), and `recover_pending` (`recovery.rs`: the journaled TUN target wins over changed settings, TUN needs `operator_release`, `Import` is refused). `session.rs` publishes `SessionStatus.health` with every status.

### `crates/cli` (`v2ray-rs-cli`)

Binary `v2ray-rsctl`: headless control of `v2ray-rsd` with human-readable tables or `--json`. Exit codes: `0` success, `1` operation failure, timeout, or conflict, `2` usage or daemon validation, `3` daemon unreachable, `4` unauthorized or version mismatch. Normal deps: `v2ray-rs-core`, `v2ray-rs-protocol`, `clap`, `serde_json`, `toml`, `libc`, `tokio` (`rt`, `macros`, `signal`, `net`, `io-util`, `sync`). Dev-deps: `tempfile`, `tokio` (`rt-multi-thread`, `time`, `process`, `io-util`, `macros`, `sync`).

Production modules (`src/`):

- `main.rs` — `Args` (global `--socket`, `--profile`, `--*-dir`, `--json`), `Command` enum, clap failure handling, process exit.
- `paths.rs` — `resolve()` maps the flags to the socket path and the expected daemon identity.
- `client.rs` — `connect()` and `snapshot()` over `DaemonClient`.
- `cmd.rs` — `connect [--node]`, `disconnect`, `status`, `daemon status|stop`.
- `logs.rs` — `logs --tail N` reads `<state_dir>/logs/v2ray-rsd.log` (regular file owned by the effective UID, group/other write bits rejected, 5 MiB + 64 KiB size cap, 64 KiB per line); `--follow` streams log batches, prints dropped-line notices, and exits `0` on `SIGINT`/`SIGTERM`.
- `manage.rs` — `node list|add|rm|enable|disable|ping|real-delay`, `sub list|add|refresh|rm`. A refresh of all subscriptions reconnects after a timeout or a non-remote protocol error and never retries the failed target.
- `select.rs` — node selectors: UUID, `sub/name`, or unique name; an ambiguous selector lists candidates and exits `2`.
- `utilities.rs` — `geodata status|update`, `tun recover [--operator-release]`, `config preview --node`, `settings export|import [--force]` (`force_baseline`).
- `input.rs` — `open_regular()` (`O_NOFOLLOW | O_NONBLOCK`, regular file only) and `read_utf8_bounded()` (1 MiB cap) for the `logs --tail` and `settings import` reads.
- `output.rs` — `CliError`, `exit_code_for()`, `emit()`, `status_human()`, `redact_text()`.

Integration tests (`tests/cli.rs`): runs the built `v2ray-rsctl` against an isolated `v2ray-rsd` (`V2RAY_RSD_PATH`, else `target/debug/v2ray-rsd`; build it first with `cargo build -p v2ray-rs-daemon`).

### `crates/run` (`v2ray-rs-run`)

No workspace deps (`libc` only). Production binary: `src/main.rs`. Minimal setuid-root wrapper that resolves `v2ray-rs-bypass`, drops real/effective/saved UID and GID, clears supplementary groups, sanitizes the environment, closes inherited file descriptors via `/proc/self/fd`, and `execvp`s the requested command. Used only for the xray TUN *Run with bypass* action so app-launched tools exit the tunnel by UID via `ip rule uidrange`.

### `crates/netctl` (`v2ray-rs-netctl`)

Normal deps: `v2ray-rs-tun-session`, `rtnetlink`, `tokio` (`rt`, `macros`, `net`), `clap`, `futures`, `libc`. Dev-deps: `tempfile`, `v2ray-rs-core` (test-only). Feature: `privileged-tests = []`.

Production modules (`src/`): `main.rs`, `net.rs`, `ownership.rs`, `validate.rs`. Integration tests (`tests/`): `privileged.rs`.

Minimal privileged route helper binary invoked by the process layer for xray TUN, since xray creates the device but does not program routes on Linux. Automatic commands require `--journal` and `--session-id`; `reserve` establishes kernel ownership before xray spawn. Legacy operator cleanup requires explicit `--force-legacy`. Subcommands, all idempotent and argument-validated before any netlink call: `xray-up` (link up, assign address, add a device-bound default route in table 2023 and policy rules at priorities 9000–9002, with IPv6 equivalents when configured; installs a `uidrange` policy rule at priority 8998 when `--bypass-uid` is given; repeatable `--exclude <CIDR>` installs priority-8997 rules sending those prefixes to table `main`, replaced on every `xray-up`), `xray-down` (remove exact journaled resources and the verified device), and `recover --singbox|--xray` (verify xray ownership before exact cleanup; refuse automatic sing-box cleanup without ownership evidence). It is `setcap`'d with `cap_net_admin` and restricted to the `v2ray-rs` group with `root:v2ray-rs` ownership and mode `0750`.

### `crates/tun-session` (`v2ray-rs-tun-session`)

No workspace deps (`serde`, `serde_json`, `uuid`, `tempfile`, `libc`). Production library module: `src/lib.rs`. Shared versioned TUN/ownership journal schema and bounded owner-only atomic I/O. Used by core, netctl, and antidpi so privileged helpers do not depend on the full domain crate. Recovery verifies session, boot, network namespace, device identity, and exact recorded route/rule objects. Unknown or legacy ownership requires operator recovery.

### `crates/antidpi` (`v2ray-rs-antidpi`)

Normal deps: `v2ray-rs-tun-session`, `nfq`, `clap`, `log`, `thiserror`, `libc`, `serde`, `serde_json`, `env_logger`, `uuid`. Dev-dep: `tempfile`. Feature: `privileged-tests = []`.

Library production modules (`src/lib.rs`): `engine.rs`, `error.rs`, `flow.rs`, `fooling.rs`, `fw.rs`, `nft.rs` (hand-rolled NFPROTO nf_tables netlink client), `packet.rs` (hand-rolled L3/L4 IPv4/TCP/UDP parsing & checksums), `positions.rs`, `quic.rs`, `rawsend.rs`, `state.rs` (owner-only `antidpi.v1.json` journal), `strategy.rs` (nfqws2-like strategy chain DSL), `tls.rs`.

Binaries (`Cargo.toml` ordinary `[[bin]]` targets):
- `v2ray-rs-antidpi` (`src/main.rs`) — Production CLI; also includes `#[path="../../core/src/models/inline_domains.rs"] mod inline_domains`. Subcommands: `check --strategy …`, `run --queue N --strategy … [--host D]... [--hosts F] [--no-fw]`, `install-rules --queue N [--host D]... [--hosts F]`, and `remove-rules [--sweep]`.
- `v2ray-rs-antidpi-censor` (`src/censor.rs`) — Ordinary `[[bin]]` target, built for test use as a censor emulator driven by `tests/privileged.rs` inside throwaway network namespaces.
- `v2ray-rs-antidpi-probe` (`src/probe.rs`) — Ordinary `[[bin]]` target, built for test use as a rawsend probe used by the netns harness with `tcpdump`.

Integration tests (`tests/`): `privileged.rs`. The process crate drives `v2ray-rs-antidpi` as an external binary — never a crate dependency (`crates/process/src/antidpi.rs`). Settings live in `[antidpi]` of `settings.toml`; an empty strategy list delegates to built-in `DEFAULT_CHAINS`. Technique catalog and strategy DSL: `docs/antidpi-registry.md`. It is `setcap`'d with `cap_net_admin,cap_net_raw`, restricted to the `v2ray-rs` group with `root:v2ray-rs` ownership and mode `0750`.

### `crates/tray` (`v2ray-rs-tray`)

Normal dep: `v2ray-rs-core`. Dev-deps: `chrono`, `uuid`, `zbus`.

Production modules (`src/`):
- `tray.rs` — `AppTray` implements `ksni::Tray` (StatusNotifierItem). `icon_name()` returns an empty string, and `icon_pixmap()` supplies state-specific ARGB32 icons. Menu items: Connect/Disconnect toggle, status label, Open Main Window, Quit. `TrayService::spawn()` takes `watch::Receiver<TraySnapshot>`, `Notifier`, `on_action`, and `tray_id` (does not listen to process events directly or set up an icon theme); `TrayHandle::notify_state_change()` emits transition notifications.
- `icons.rs` — Embeds symbolic SVGs for disconnected/connected/error states. `render_svg()` replaces `currentColor` with `#DEDDDA` and renders ARGB32 pixmaps. Startup does not install icons or update an icon cache.
- `notification.rs` — Desktop notifications via `notify-rust` on a dedicated `v2ray-rs-notify` worker thread (bounded queue cap 8, 5s D-Bus timeout) for state transitions.

### `crates/ui` (`v2ray-rs-ui`)

Normal deps: `v2ray-rs-core`, `v2ray-rs-protocol`, `v2ray-rs-tray`. Optional deps: `relm4` + `glib-build-tools` + `ipnet` (`gtk-ui`), `gpui-kit` + `zbus` (`gpui-ui`), and `gpui-test-support = ["gpui-kit?/test-support"]` (dev-only). `build.rs` compiles `icons.gresource` under `gtk-ui`.
Features: `default = ["gpui-ui", "geodata-fetch"]`; `run()` starts GPUI. Use `--no-default-features --features gtk-ui,geodata-fetch` to select the optional GTK frontend. Without either UI feature, headless/shared modules compile but the binary cannot open a window.

Always-compiled shared / headless-capable production modules (`src/lib.rs`, plus `qual_workload.rs` when `gtk-ui` or `gpui-ui` is enabled):

- `cli.rs` — `CliArgs` (`--socket`, `--profile`, `--config-dir`, `--data-dir`, `--cache-dir`, `--runtime-dir`, `--state-dir`, `--reset-instance`, `--install-icons`, `--i-understand`).
- `desktop/` (production) — Shared toolkit-independent desktop controller:
  - `mod.rs` — `Desktop` state machine, active node/session/lifecycle/probe/draft coordination shared by GPUI and GTK.
  - `import_link.rs` — `decode_import_link()` stripping `v2raytun://import/` deep links.
  - `bridge.rs` — `DaemonBridge` owns the daemon subscription, reconnect policy, snapshots and RPC receipts.
  - `persistence.rs` — Settings/routing draft reconciliation, revision/sequence ordering, quit/restart writer barriers.
  - `projection.rs` — Session state, health, transition notifications and `TraySnapshot`.
  - `runner.rs` — `ServiceRunner`, `LogDelivery` (10,000-line tail behind coalesced paint wake), tray admission, runtime shutdown order.
  - `session.rs` — Projects daemon events into local session events.
  - `privileges.rs` (`#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]`) — Shared TUN/Anti-DPI privilege grant coordination.
- `i18n.rs` — Shared `gettextrs` (`LC_MESSAGES` + `locale/{en_US,ru_RU}`) initialization and `tr()` used by both GPUI and GTK.
- `logging.rs` — App logger initialization (`v2ray-rs.log` + stderr, `V2RAY_RS_LOG`).
- `platform.rs` — Early startup orchestration (CLI parsing, locale, `InstanceLock`/`InstanceStamp`, display check preferring `WAYLAND_DISPLAY` over `DISPLAY`, `dbus_activation` under `gpui-ui`, `gtk_activation` under `gtk-ui && !gpui-ui`).
- `qual_workload.rs` (`#[cfg(any(feature = "gtk-ui", feature = "gpui-ui"))]`) — Qualification log delivery helper.

GPUI frontend (`#[cfg(feature = "gpui-ui")]`):

- Production (`gpui_app/`): `mod.rs` (entry), `live.rs` (production runtime/services/desktop wiring), `shell.rs` (main window/view/rendering), `lifecycle.rs` (window/tray/D-Bus activation/quit state machine), `preferences.rs` (Preferences pages: System, Network, Routing, DNS, TUN, Anti-DPI), `theme.rs` (builtin + `<config_dir>/themes` custom themes), `workflows.rs` (shell-free workflow controllers & parity logic), `fixture.rs` (deterministic fixture driver).
- Test-only (`#[cfg(test)]`): `gpui_app/preferences_bounds.rs`.
- Example (`examples/`, `required-features = ["gpui-ui"]`): `gpui_shell.rs`.

GTK frontend (`#[cfg(feature = "gtk-ui")]`):

- Production:
  - `app/` — `mod.rs` (Relm4 root component and `Desktop` adapter), `bootstrap.rs` (runtime, tray and daemon target), `config_regen.rs` (restart banner), `dialogs.rs` (recovery dialog).
  - `config_preview.rs` — Displays the daemon's redacted config preview.
  - `logs.rs` — Process log viewer backed by `LogDelivery`.
  - `nodes.rs` — Manual proxy node editor page.
  - `preferences/` — `mod.rs`, `antidpi.rs`, `network.rs`, `routing.rs`, `system.rs`, `tun.rs`, and `dns/{mod.rs,effective.rs,hosts.rs,rules.rs,servers.rs}`.
  - `subscriptions/` — `mod.rs`, `rows.rs`, `dialogs.rs`.
  - `wizard.rs` — First-run onboarding wizard.
- Test-only: `#[cfg(test)]` `app/tests/{desktop_reference.rs,lifecycle_recovery.rs}`; `#[cfg(all(test, feature = "gtk-ui"))]` `gtk_test.rs` (dedicated GTK thread harness).

Integration tests (`tests/`): `frontend_roundtrip.rs` (workspace handoff through an isolated daemon).

### Data flow

```
Subscription URL/File/JSON → fetch → decode (base64/plaintext/JSON) → parse → reconcile → subscriptions.json
Manual Node Editor → DaemonBridge → daemon WorkspaceStore → custom_nodes.json

GPUI (gpui_app/live.rs) or GTK (app/mod.rs)
  ↔ desktop::Desktop + ServiceRunner ↔ DaemonBridge ↔ DaemonClient
      ↓ (Unix socket → v2ray-rsd → connect preflight)
    ConfigWriter → ConfigGenerator (v2ray/xray/sing-box) → runtime_dir/generated/<backend>.json
      ↓
    process::session::spawn → ProcessManager
      ├─ [TUN] tun_session.v1.json + (xray: netctl xray-up/xray-down | sing-box: auto_route)
      ├─ [Anti-DPI] v2ray-rs-antidpi install-rules + engine child + remove-rules
      ├─ spawn backend binary (run -c <config>)
      └─ stdout/stderr → strip_ansi + credential mask → LogBuffer + RotatingFileWriter + EventSender
      ↓
    SessionEvent → daemon IPC (reliable control lane + bounded lossy log lane) → DaemonBridge → Desktop + UI + tray

v2ray-rsctl (crates/cli) → DaemonClient → Unix socket → v2ray-rsd rpc.rs → controller / WorkspaceStore / session
```

## Linux Services

`pkg/services/` owns the system and user units (`systemd/v2ray-rsd.service` and `systemd/v2ray-rsd.user.service`), the account fragment (`sysusers/v2ray-rs.conf`), the directory fragment (`tmpfiles/v2ray-rs.conf`), and the SysV script (`sysv/v2ray-rsd`, installed as `/etc/init.d/v2ray-rsd`).

System mode uses `/etc/v2ray-rs` for config, `/var/lib/v2ray-rs/data` for data, `/var/lib/v2ray-rs/state` for state, `/var/cache/v2ray-rs` for cache, and `/run/v2ray-rs/private` for runtime. The group-accessible socket is `/run/v2ray-rs/v2ray-rsd.sock`, outside the private runtime directory.

Keep `UMask=0077` in both units. Keep the system unit's bounding set at `CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW CAP_SETUID CAP_SETGID`. Do not add `NoNewPrivileges=yes` or directives that imply it. File-capability helpers and backends need privilege changes on exec. The setuid bypass wrapper also needs that behavior.

Installation does not start or enable either systemd unit or register the SysV service. To migrate a desktop profile, provision the system account and roots (`sudo systemd-tmpfiles --create` is required on Debian/Ubuntu before importing because `postinst` does not create system workspace directories), stop the source daemon, then run `v2ray-rsd import-user-data` before enabling or starting the system service. Debian packaging lives in `pkg/debian/` and builds `v2ray-rs-amd64.deb` via `scripts/build-deb.sh` or `make deb` (repacking the verified release tarball with `dpkg-deb -Zxz --root-owner-group --build`; `[package.metadata.deb]` is removed from `crates/ui/Cargo.toml`). See [setup and migration](docs/ARCHITECTURE.md#setup-and-migration) for systemd and SysV commands. Use `v2ray-rsctl status` to check the selected daemon.

`make test-services` runs static checks. Tier B requires root, running systemd, and `V2RAY_RS_SERVICE_SMOKE=1`. Run `make test-sysv-init` only in a disposable container as an unprivileged user with `V2RAY_RS_SYSV_SMOKE=1` and `start-stop-daemon`. Provision an empty `/run/v2ray-rs` owned by the test user with mode `0750`, as in the release `tarball-smoke` job. The check uses the default system socket there.

## Key Patterns

- **Tagged enums for serde**: `ProxyNode`, `TransportSettings`, `RuleMatch`, `SubscriptionSource`, `DnsRuleMatch` all use `#[serde(tag = "...")]` for self-describing JSON/TOML.
- **Atomic file writes**: All persistence goes through `tempfile::NamedTempFile` → `persist()` to avoid corruption.
- **Isolated test paths**: Persistence tests create isolated directories via `AppPaths::for_profile_in()` (or deprecated `AppPaths::from_paths()`); `test_fixtures.rs` in `crates/core/src/config/` and `tests.rs` submodules are `#[cfg(test)]`.
- **Workspace dependencies**: All shared deps declared in root `Cargo.toml` `[workspace.dependencies]` and used via `.workspace = true`.
- **Edition 2024**: Uses Rust edition 2024.

## Versioning

When bumping the version, update all four places:
1. `Cargo.toml` — `[workspace.package] version`
2. `pkg/archlinux/PKGBUILD` — `pkgver`
3. `pkg/archlinux/bin/PKGBUILD` — `pkgver`
4. `CHANGELOG.md` — new section + link refs at bottom

Then run `cargo check` to regenerate `Cargo.lock`.

Release artifacts, the glibc floor, and the AUR publish order: `docs/RELEASE.md`.

## OpenSpec

Feature specifications live in `openspec/specs/` (canonical) and `openspec/changes/` (per-change deltas, archived after implementation). Each change has a proposal, design, delta specs, and task breakdown.

# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.24.0] - 2026-12-31

### Added
- Add `v2ray-rsd`, a headless daemon that manages workspace data and backend sessions over an authorized Unix socket in user or system mode.
- Add `v2ray-rsd import-user-data` to copy a user workspace into the system workspace while both daemons are stopped. Use `--force` only to replace files in a non-empty target. A pending import blocks daemon startup until you run `v2ray-rsd import-user-data --recover` with the same target directory overrides. Recovery preserves later edits and does not undo completed imports.
- Add `v2ray-rsctl` for headless daemon control, live logs, node and subscription management, probes, recovery, redacted config preview, and settings import and export. Use `--json` for scripts.
- Ship `v2ray-rsd` and `v2ray-rsctl` with both Arch packages, the Debian/Ubuntu `.deb`, the release tarball, and the AppImage.
- Add systemd system and user units and `sysusers.d` and `tmpfiles.d` fragments to the Arch packages, Debian/Ubuntu `.deb`, and tarball. Add the SysV init script to the Debian/Ubuntu `.deb` (as conffile `/etc/init.d/v2ray-rsd`) and tarball only.
- Add Debian `.deb` packaging (`pkg/debian/{control.in,conffiles,postinst,prerm,postrm}`, `scripts/build-deb.sh`, `make deb`) publishing `v2ray-rs-amd64.deb` and bare-filename `v2ray-rs-amd64.deb.sha256` with POSIX `dash`-clean fail-closed maintainer scripts, best-effort `systemctl daemon-reload` when `/run/systemd/system` exists (Arch hook unchanged), `remove`/`purge` data and account retention, and opt-in `install.sh --deb` / `V2RAY_RS_INSTALL_METHOD=deb` (including 4-arg `scripts/gen-installer.sh` baking `DEB_SHA256`, `scripts/test-deb-hooks.sh`, `scripts/test-deb-hook-namespace.sh`, and the 4-distro `deb-smoke` matrix gating `release`).

### Changed
- **Breaking:** Upgrade `v2ray-rsd`, `v2ray-rsctl` and the GUI together, then restart the daemon. IPC version 2 rejects version 1 peers.
- **Breaking:** GPUI and GTK now require `v2ray-rsd`. Quitting the GUI keeps the tunnel running. Use **Disconnect** or `v2ray-rsctl disconnect` to stop it. The GUI can start a missing user daemon automatically. Set `--socket` or `V2RAY_RS_SOCKET` to connect to a specific daemon instead.
- Require the daemon, CLI, and five service templates before writing a current tarball install. Stable releases through `0.23.1` do not require these files.
- The tarball installer writes system service files for eligible root prefixes. Non-root installs can opt in to a systemd user unit with `V2RAY_RS_INSTALL_USER_UNIT=1`. Installing service files does not enable or start a service or migrate user data.
- Lower the Linux release GNU build floor from `debian:trixie` (`GLIBC_MAX=2.41`) to `debian:bookworm` (`GLIBC_MAX=2.36`, `Swatinem/rust-cache` `prefix-key: v1-bookworm`, `libfuse2` for `appimage`) across `tarball`, `tarball-smoke`, and `appimage`, verify `readelf -d` + `objdump -T` on `v2ray-rs-ui`, `v2ray-rsd`, and `v2ray-rsctl`, and adapt `scripts/smoke-gpui-package.sh` for Weston 10 CLI flags.
- Remove `[package.metadata.deb]` from `crates/ui/Cargo.toml` in favor of `pkg/debian/` and `scripts/build-deb.sh` (`make deb`), and update non-root Debian/Ubuntu package guidance in `scripts/install.sh` and `scripts/install-appimage.sh`.

### Fixed
- Enable `v2ray-rs-core` integration tests (`dns_suffix_heal` and `routing_rules_wildcard_roundtrip`) without `test-utils`, remove unused `v2ray-rs-core/test-utils` feature, slim workspace `tokio` features per crate (removing `full` from `v2ray-rs-netctl` and `v2ray-rs-tray`), remove unused/duplicate Cargo dependencies (`serde`/`tempfile` in `subscription`, `uuid` in `process`), gate `ipnet` under `gtk-ui` and `gpui-kit` `test-support` behind `gpui-test-support` in `v2ray-rs-ui`, add `--locked` per-feature Clippy gates to CI and `Makefile`, and clear `--no-default-features` / no-`geodata-fetch` UI lint issues.
- Sync `docs/ARCHITECTURE.md`, `AGENTS.md`, `docs/RELEASE.md`, `docs/real-delay-privacy.md`, `docs/TUN_ACCEPTANCE.md`, `README.md`, `CONTRIBUTING.md`, `Makefile` help, and `PKGBUILD` comments with current manifests, workflows, installers, grant signature, `netctl reserve`, and pixmap-only tray rendering.
- Fix stray inner single quotes in `scripts/test-arch-hook-namespace.sh` and fail `scripts/smoke-gpui-package.sh` on exit `0`, timeout (`124`), or any exit code other than `1` during the no-display probe.
- Verify `https://` connection health probes end to end through the `CONNECT` tunnel via an injectable `HealthProber` seam on `SessionRequest` (rejecting bare `200 Connection established` without a prober), backed by `HttpHealthProber` in `v2ray-rs-subscription` (`reqwest` + `rustls` with `Proxy::all`, `.no_proxy()`, no redirects, and the configured timeout) wired by the daemon.
- Continuously drain `ProbeRunner` `stderr` into a bounded 64 KiB ring buffer from `start()` through exit/stop and bound `wait_ready()` `TcpStream::connect` calls by the startup deadline to prevent deadlocks on verbose backends.
- Preserve polkit stderr and exit status on `BrokenPipe` during relocating privilege grants, reconcile `check_prior` after `recover_interrupted` rolls back a target, write `$STATE` atomically under `umask 077`, gate `$STATE`/`$txdir` cleanup on `rollback_failed`, expand `getcap` fallback lookup to `/usr/sbin/getcap`, `/sbin/getcap`, and `/usr/bin/getcap` with executable checks, decode `/proc/self/mounts` octal escapes as raw bytes before UTF-8 conversion, and verify group enrollment with `getgrouplist`.
- Enforce the deadline during post-exit pipe draining in `wait_engine_ready`, drain `antidpi_log_handles` unconditionally on failure/cancel/stop, handle `antidpi_exit_unverified` even when `antidpi_rules_installed` is false, poll `child.try_wait()` and retry transient `ifindex` misses during TUN device waits so early `xray` exits report `ExitedBeforeReady` immediately, abort `run_command` readers on cancellation, trigger supervisor shutdown when all `SessionHandle` clones drop, and count `RecvError::Lagged` skips into `LogBatcher` drop reporting.
- Normalize DNS pin domains as ASCII-lowercase without trailing dots, isolate blocking `getaddrinfo` lookups onto dedicated threads off Tokio's blocking pool, accept prerelease semver suffixes on the first stdout line only, strip trailing `" (deleted)"` when matching orphaned `/proc/<pid>/exe` paths, clamp `PinnedProcess::wait_exit` poll timeouts to `1..=i32::MAX`, and avoid removing `backend.pid` in `ProcessManager::drop` while the child is still alive.
- Emit sing-box `dns.client_subnet` at the top level of `dns`, encode mixed port rules exclusively via `port_range`, restrict sing-box VLESS `flow` to `xtls-rprx-vision`, lowercase `tls.utls.fingerprint`, supply `"chrome"` uTLS when REALITY omits a fingerprint, and emit `experimental.cache_file` whenever FakeIP is enabled.
- Route TUN `exclude_domains` and `exclude_processes` through a direct resolver scope (`dns-direct` on Xray, `sys-dns-bootstrap` on sing-box) when user DNS is disabled or all sing-box DNS servers detour through the proxy, and report `sys-dns-bootstrap` in Effective DNS for derived sing-box TUN DNS.
- Exclude REALITY from `ProxyNode::tls_verify_disabled()`, omit unverified non-REALITY TLS nodes across V2Fly, Xray, and sing-box Real Delay probes, and always emit a random `clash_api.secret` in `SingboxProbeGenerator`.
- Clear `via_node` when changing a routing rule action away from `Proxy`, ignore `via_node` on disabled or non-`Proxy` rules, and skip disabled rules in runtime config validation.
- Enforce explicit `dns.servers[].detour` validation (`"direct"` or `"proxy"`), align private-DNS flagging with non-TUN Xray direct detours, reject empty `VlessConfig.encryption`, reject `host:port` node addresses, bound and sanitize TUN exclusions and anti-DPI strings, include `id` in `Subscription::runtime_state_eq`, reserve `"dev"` and require a leading lowercase ASCII letter for custom profiles, and fix `LogBuffer::with_capacity(0)`.
- Harden core filesystem, PATH, and geodata handling: open active and rotated logs with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and owner checks, require regular files and absolute `PATH` segments with `/dev/null` stdin during backend probes, ignore empty/relative `XDG_RUNTIME_DIR`/`XDG_STATE_HOME`, avoid symlinks and preserve subdirectories during legacy relocation, validate legacy TUN recovery interface names, cap preset slugs and skip unreadable preset entries, classify only `EWOULDBLOCK` as lock contention, create config/geodata/index directories with mode `0700`, fix `needs_update` overflow, deduplicate canonical rule-set tags, pre-validate and persist rule-sets, and clear `--no-default-features` warnings in `v2ray-rs-core`.
- Fix RFC 9369 QUIC v2 Initial detection (`0x10` type, rejecting `0x00` Retry) and bound UDP/443 nftables rules with `ct packets 1..=12` in `v2ray-rs-antidpi`, strip one trailing dot before checking `HOSTLIST_MAX_LINE_BYTES` (253) in `load_hosts()`, and guard `v2ray-rs-antidpi-censor` `decode_hex()` against non-ASCII input.
- Decouple `v2ray-rs-netctl recover --singbox` from `xray_down()` so table 2022 recovery preserves Xray state, guard legacy IPv6 rule/route flushers with `host_has_ipv6()`, treat `ENODEV` on owned TUN deletion in `Owner::cleanup()` as satisfied after re-verifying the live index, and compare parsed route/rule semantics in `verify_inventory()` while ignoring volatile `RTNH_F_LINKDOWN` and `RTA_CACHEINFO`.
- Route GPUI session connect, node-switch, disconnect, tray, health, DNS, engine-degradation, pin, transition-notification, and probe flows through the shared `Desktop` controller and `ProbeResults`, keep `Stopping` blocked on pending cleanup no-ops, run orphan PID reaping before startup TUN recovery, preserve all 8 built-in themes and surface parse errors across `ThemeRegistry::watch_dir` reloads, move backend/capability/theme/SNW/reset probes off the UI thread, support first-time relocating privilege grants with shared `HelperAccess` logic, switch GPUI subscription edits/refreshes to ID-scoped merging with corrupt-store Reset Data banners, and fix GPUI manual-node cache invalidation, `node_real_delay` tracking, `minimize_to_tray` sync, effective-profile Config Preview, case-insensitive HTTP(S) public-target and `ProxyNode::validate()` form checks, DNS IP-only hint and enable/strategy validation, TUN backend/bypass gating, Anti-DPI domain normalization, and Logs scroll/copy behavior.
- Fix shared UI infrastructure defects: clear stale `pending_direct_target` and `deferred_connect` on `Stopping`/disconnect in `Desktop::intents`, report `routing_save_error` in `finish_quit()`, align `runner_gate()` with `may_stop_from_tray()`, fold `foreign_tun_owner` into `tray_snapshot()`, add RAII `ProbeGuard` slot release on panic/cancel, snapshot expected `AppSettings` by value in `WorkspaceStore::enqueue_preferences`, move corrupt subscription/manual-node files aside on reset, bound `GeodataRefreshService::shutdown()` and skip disabled subscriptions while canonicalizing rule-set tags and rejecting broken binaries, and deduplicate GTK bootstrap through `platform.rs` with corrected D-Bus `StatusNotifierWatcher` interface selection and `gtk-update-icon-cache` reaping.
- Align GTK frontend behavior: switch the cleanup banner to Operator Recovery when `cleanup_recovery` is required (hiding the button while in flight), add `suppress_emit` guards and full control sync in System/Network/TUN preferences, add the optional IPv6 CIDR field in GTK TUN preferences, filter disabled subscriptions out of routing `via_node` choices, and render contiguous `routing_rules.runs()`.
- Bound DNS concurrency (`MAX_CONCURRENT_DNS = 16`, holding permits until `getaddrinfo` returns with per-batch lowercase hostname deduplication) and run TCP latency pings with indexed `.buffer_unordered()` to avoid head-of-line blocking while preserving input order in `v2ray-rs-subscription`.
- Classify blocked redirects as `FetchError::InvalidUrl`, add non-transient `ResponseTooLarge` and `InvalidEncoding` variants, check response size before extending buffers, map mid-stream timeouts to `Timeout`, format `PrivateTargetRejected` from its rejected host field, disable ambient proxies (`.no_proxy()`) on `SubscriptionService`'s production client, and share a process-wide default refresh semaphore.
- Filter empty optional strings across URI/VMess parsers, default empty VMess `scy` to `"auto"`, accept string/checked `u32` `alterId`, preserve `:` in Trojan passwords, share one whitespace/padding-tolerant base64 decoder with a single decode pass, enforce JSON bundle element/node caps early without per-element `routing`/`dns` cloning, require config objects before bundle mode, and read object-form DNS `port` values.
- Remove public `From<tonic::...>` trait impls and unused `Timeout` from `ObservatoryError`, pre-mark omitted probe indices as settled in `observatory_delays`, and skip omitted Clash API requests while surfacing total API failure diagnostics in `singbox_delays`.
- Harden `v2ray-rs-tray`: route desktop notifications through a single dedicated `v2ray-rs-notify` worker thread with a bounded queue (cap 8) and 5-second D-Bus timeout, escape markup only in notification `body`, initialize `AppTray` from `snapshot_rx.borrow_and_update()`, shut down the SNI service in `Drop for TrayHandle`, exit the snapshot listener when `handle.update()` returns `None`, escape HTML in `ToolTip.description`, and demultiply `resvg` pixels to straight ARGB32.
- Apply `AppearanceSettings` to the GPUI window on daemon snapshot, discard, settings reset, and save rollback, initialize GPUI on the Workspace surface before the first snapshot arrives, and start the development qualification workload once subscription snapshots arrive in GPUI and GTK.
- Scope daemon `config_preview` to the selected node and enabled `via_node` detours using `resolve_effective_config()`, return `PayloadTooLarge` instead of dropping oversized RPC responses, keep `DaemonBridge` from entering `Reconnecting` on out-of-band RPC failures before `Ready`, and gate GPUI startup status, preview, and passive privilege probes on `Ready` without overwriting grant feedback or raising grant-failure banners.
- Show the missing-geodata banner in GPUI only when enabled routing rules, custom DNS rules, or active imported profiles require GeoIP/GeoSite files on a non-sing-box backend.
- Fail fast in `pkg/services/sysv/v2ray-rsd` when `v2ray-rsd` exits before becoming ready, check smoke-user group membership upfront in `scripts/test-sysv-init.sh`, fix bookworm/deb smoke scripts (`python-yaml`, `v2ray-rs:x:0:` order in `test-deb-hook-namespace.sh`), and document the Debian 12 Mesa 22.3.6 Lavapipe Xvfb EGL/GL `llvmpipe` fallback.
- Remove the unused `v2ray-rs-daemon` entry from root `[workspace.dependencies]` and avoid PID file inode reuse in `crates/daemon/src/readiness.rs` tests.

### Security
- Escape shell and fish metacharacters in `setup_path`, reject relative or `..`-segment `V2RAY_RS_INSTALL_DIR` values, resolve symlinked ancestors in `is_nosuid`, exit `130`/`143` on `SIGINT`/`SIGTERM` after cleaning up temp directories, guard `install_license` on piped `curl | sh` runs, and omit `%U` from generated AppImage `.desktop` entries across `scripts/install.sh` and `scripts/install-appimage.sh`.
- Narrow `.github/workflows/release.yml` and `aur-publish.yml` to top-level `permissions: contents: read` (granting `contents: write` exclusively on the `release` job), pin external GitHub Actions across all three workflows to 40-char commit SHAs, test the uploaded `install.sh` artifact directly in `tarball-smoke`, and harden `scripts/stamp-release-pkgbuilds.sh` to check `sha256sum` exit status before parsing, stage both recipes inside `$assets` with mode `0644`, validate both before replacing either, and avoid word-splitting temp paths.
- Sanitize combined `self.held` + incoming chunks before retaining a redacted UTF-8-aligned tail in `StreamRedactor` and back up to valid UTF-8 boundaries in `read_bounded_line` / `read_bounded_chunk` so secrets split across 16 KiB chunks cannot leak and multi-byte UTF-8 sequences stay intact.
- Pass `--strategy=`, `--host=`, `--hosts=`, and `--journal=` as single `=`-joined `OsString` arguments in `v2ray-rs-antidpi` and `v2ray-rs-netctl` invocations so hyphen-prefixed values (such as `--help` or `-hosts.txt`) cannot be parsed as flags.
- Check file-capability mount support on canonical paths in `grant()`, and enforce `uid == getuid()` and mode `0600` (`mode & 0o077 == 0`) in `PidFile::read_entry`.
- Harden `v2ray-rs-run` before `getpwnam_r` and privilege drop: disable core dumps (`PR_SET_DUMPABLE=0`), close inherited FDs `>= 3`, scrub the environment with `libc::clearenv()` and an allowlist (injecting `PATH`/`HOME`/`USER`/`LOGNAME` after lookup), and write fatal errors via `libc::write(2, ...)` and `libc::_exit(1)`.
- Harden `v2ray-rs-tun-session`: pin `/proc/self/ns/pid` `(dev, ino)` in `Ownership`, reject PIDs outside `2..=i32::MAX` and `ppid <= 1`, confirm `/proc/<pid>/stat` `NotFound` with `kill(pid, 0) == ESRCH`, check `libc::geteuid()` in `read_with_owner()`, move `tempfile` to dev-dependencies, and write journals via a pinned, owner-only `0700` parent directory descriptor (`O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`, `(dev, ino)` check, `openat`/`renameat`).
- Harden `v2ray-rs-netctl` and `v2ray-rs-antidpi`: move `netctl` locking after CLI and journal validation onto a per-euid, per-netns lock inside a verified `0700` runtime directory with strict `0600` owner/link checks, require `IFF_TUN` and reject `IFF_TAP` across sysfs and netlink (`InfoData::Tun`), reject `/0`, link-local, and IPv4-mapped IPv6 TUN addresses, verify `InfoKind::Dummy` and empty/matching alias before tagging `v2ray-rs-own`, persist `device_ifindex` and `Phase::Applying` before marking `IfAlias`, pass `ifindex` in legacy `xray-down`, tighten `antidpi` `owner_pid_valid` to `2..=i32::MAX`, require absolute `V2RAYRS_ANTIDPI_STATE`, unlink anti-DPI journals through pinned parent `unlinkat`, and use `checked_add` in `nft.rs` offset decoding.
- Enforce fail-closed TLS/security parsing across VLESS, VMess, Trojan, and JSON import, call `ProxyNode::validate()` inside `parse_uri()`, reject SIP002 `?plugin=`, allowlist supported JSON routing rule keys and require string `"type"`, reject private/local domains in imported `dns.hosts`, and block additional RFC 6890 non-public IP prefixes (`192.0.0.0/24`, `fec0::/10`, `2001::/32`, `100::/64`, `2001:2::/48`) in subscription SSRF checks.
- Update `zbus` (`5.19.2`, `6.11.1`) and `zvariant` (`5.15.2`) for `RUSTSEC-2026-0724`, `RUSTSEC-2026-0740`, and `RUSTSEC-2026-0741`, and update yanked `pin-project-lite` (`0.2.19`) and `serde` (`1.0.230`).

## [0.23.1] - 2026-12-25

### Changed
- Align `README.md`, `CONTRIBUTING.md`, and `docs/RELEASE.md` with the current installers, source-build flags, Xray TUN version floor, Rust toolchain pinning, and verified `v0.23.0` release and `v0.22.1` rollback records.
- Ensure a trailing newline in `docs/real-delay-privacy.md`.

## [0.23.0] - 2026-12-25

### Added
- Ship the GPUI desktop frontend, bundle selected X11 and XKB libraries in the AppImage, and set the Rust 1.100 build floor.
- Add or remove individual domains in Anti-DPI preferences. The filter matches names from either the inline list or the existing hostlist file.
- Provide all six Preferences pages, an Effective DNS summary, redacted config preview, confirmed runtime-change discard, Real Delay and availability probes, and a first-run wizard in the GPUI frontend.
- Support drag-and-drop and keyboard or button reordering in GPUI for routing runs, subscriptions, nodes, and manual nodes, plus All, Enabled, and Reachable node filters.
- Add curated light and dark themes and custom JSON theme support in GPUI preferences.
- Add the `Ctrl+,` shortcut to open Preferences in both GPUI and GTK, and keep the GTK4 and libadwaita frontend available as an optional source build (`--no-default-features --features gtk-ui,geodata-fetch`).

### Changed
- Update Debian and Arch Linux package dependencies for GPUI (`libxcb`, `libxkbcommon`, `libxkbcommon-x11`, `fontconfig`, `ttf-dejavu`, and D-Bus), and keep `libcap` for privileged helpers.
- Stamp concrete SHA-256 digests into published `PKGBUILD` and `PKGBUILD-bin` release assets.
- Reject legacy `h2` transport on Xray and skip it in availability probes, warn when omitting TLS fingerprints on v2ray, and sniff SOCKS and HTTP inbounds for protocol routing rules.
- Match directive-like domain keywords literally, preserve negated (`!`) GeoSite categories in sing-box, and resolve excluded DNS domains first using domain-suffix matchers.
- Apply direct DNS detours on v2ray, give Xray excluded domains a direct domain-suffix DNS scope under TUN, and select split-horizon DNS servers by index.
- Inherit the global update interval for new URL subscriptions, cap imported subscription lines and failures, and accept hostlist files larger than the inline Anti-DPI domain limit.
- Validate complete installer payloads and AppImage self-checks before writing to the install prefix, accept tagged `V2RAY_RS_VERSION` values and historical GTK releases (`<= 0.22.1`) without development metadata, and handle spaces and `%` safely in installed AppImage desktop entries.
- Require Xray 25.10.15 or newer (the first release supporting flat outbound settings) and emit flat `settings` instead of nested `settings.vnext` and `settings.servers` for VLESS, VMess, Trojan, and Shadowsocks outbounds. The TUN minimum remains Xray 26.1.13, and v2ray configs are unchanged.

### Fixed
- Restore the GPUI window from the tray icon, application activation, and the tray menu after it was hidden.
- Keep the window open when an earlier edit fails during quit or restart. Retry cleanup without reconnecting or starting a second shutdown.
- Prevent a reopened Preferences dialog from overwriting an earlier save that was still in progress. A conflict restores the saved settings and prompts you to retry.
- Request TCP keepalive after 30 idle seconds to help prevent dropped connections behind NATs and firewalls. Set the idle time in Network preferences; at 0, Xray and v2ray use their defaults and sing-box disables keepalive.
- Restore the previous keepalive value after an invalid edit or failed save. Network preferences now display longer intervals set in the settings file.
- Repair malformed inline domain lists in Preferences by confirming a replacement domain. The hostlist file and path stay unchanged.
- Exit nonzero when the first GPUI window fails to open, and require `ttf-dejavu` in Arch Linux packages so GPUI starts without a missing-font panic.
- Keep the GPUI subscription panel width fixed on resize, and preserve keyboard focus and log tailing in virtualized lists.
- Retry GPUI window reopening once after a display loss, show the window when the tray host disappears while hidden, remask secrets and preview reveal on window recreation, and ignore activation requests during quit.
- Verify the D-Bus bus owner and retain bounded activation tokens on single-instance handoff in GPUI and GTK.
- Release the Tokio runtime before the instance lock on normal exit, and validate all paths before deleting files during `--reset-instance`.
- Keep GPUI logs in one bounded 10,000-line buffer with accurate eviction counts, clear pending GTK log delivery on Clear Logs, cap file log records at 16 KiB, and deliver tray notifications under deadlines.
- Check backend availability, geodata files, and kernel IPv6 support for TUN IPv6 addresses before connecting in GPUI and GTK, and defer connect while config regeneration, pending edits, or startup TUN recovery are running.
- Keep Connect and quit gated while another live controller owns a TUN session, and stop recovery quit loops.
- Verify the selected backend binary and wait for a durable subscription import before finishing onboarding, and decode `v2raytun://import/` links consistently in both frontends.
- Stop the running session before Apply & Restart in GPUI, serialize Discard with restart and quit, restore only runtime settings on confirmed Discard, and preserve failed edits instead of overwriting unreadable files.
- Validate Real Delay URLs and minimum 500 ms timeouts in GPUI, ignore stale probe samples from edited nodes, scope routing run moves to the matched run, and block subscription reordering while a filter is active.
- Validate the DNS enable switch before applying it, keep the DNS server editor open on a rejected save, reject stale DNS server saves as conflicts, reject DNS server port 0, and refuse duplicate routing rule IDs.
- Validate runtime inputs before generating config previews, reject stale preview reads, reset preview reveal state on path changes, and select one candidate consistently.
- Publish routing edits, subscription refreshes, geodata updates, and latency samples only after durable writes commit, roll back failed saves, preserve health-failover budgets across replacements, and enable geodata auto-update based on backend availability.
- Give Stop priority over crash recovery, bound stop and probe cleanup waits, cap failed relaunches per recovery episode, continue host-wide failover across candidates, and confirm child exit before reporting stopped.
- Remove session-owned Anti-DPI rules on every engine exit, handle `SIGQUIT` in standalone shutdown, validate hostlist files before installing rules, and ignore unknown inbound packets.
- Bind TUN device adoption and `xray-up` teardown to verified kernel reservations and interface indices, refuse cleanup under a live foreign controller, require protected paths for privileged helpers and Run with bypass, and validate proxy ports and TUN settings before saving.
- Validate GeoIP and GeoSite downloads and publish each pair together, reject path aliases and colliding directory overrides, preserve legacy references when subscriptions fail to load, and validate node addresses, UUIDs, ports, ALPN, fingerprints, and TLS settings before generating configs.
- Generated Xray configs now load on Xray 26.12.22, and its `blackhole` outbound deprecation warning no longer raises a warning toast. Failed backend config checks now log complete sanitized output before truncating the reported error.
- Omit a VLESS flow Xray rejects, such as the legacy `xtls-rprx-direct`, instead of emitting it. One such node made Xray reject the whole config and fail every node in its Real Delay batch.
- Mask the generated config's credentials in backend output captured after launch: the log view, `backend.log`, exit reasons, warning toasts and Real Delay probe errors. Only the pre-launch config check masked them before.
- Import VLESS, VMess, Trojan, and Shadowsocks outbounds from Xray JSON bundles in both the flat outbound settings that Xray 25.10.15 introduced and the older nested form.

### Security
- Update `serde_json` to 1.0.157 for [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650) and [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659).
- Redact secrets, headers, URL credentials, server array URLs, node debug output, and raw DNS or test URL inputs in config previews, error messages, and info logs.
- Restrict newly created, existing, and rotated log files and relocated configuration files to owner-only (`0600`) permissions, and refuse hardlinked instance locks and symlinked PID files.
- Reject non-public addresses and `+local://` resolvers in imported DNS profiles, require absolute paths for file subscriptions, escape retained diagnostics, and require protected root-owned paths when resolving privileged helpers.
- Validate TUN addresses and bypass UIDs before netlink changes, require kernel reservations before adopting TUN devices, and refuse cleanup when another live controller owns the TUN journal.

## [0.22.1] - 2026-11-24

### Changed
- Update Cargo dependencies within existing version constraints and the Rust 1.93 minimum.

### Fixed
- Provision the non-root CI builder's private runtime directory so firewall tests can acquire the transaction lock.

### Security
- Require `url` 2.5.9 or later to fix [RUSTSEC-2026-0592](https://rustsec.org/advisories/RUSTSEC-2026-0592).

## [0.22.0] - 2026-11-24

### Added
- Anti-DPI engine integration: an `[antidpi]` settings section (enabled, NFQUEUE number, strategy chains, hostlist), an Anti-DPI preferences page, engine lifecycle wired into the connection (rules installed before the backend starts, engine stopped and rules removed on disconnect, restart required on setting changes), and the `v2ray-rs-antidpi` helper shipped in every package and provisioned with `cap_net_admin,cap_net_raw` by the same install hook and privilege grant as the route helper.

### Changed
- Uninstalling explains that capabilities granted earlier to the system backend stay in place, so the backend is reviewed with its administrator.

### Fixed
- Verify TUN privilege grants against relocated helper paths on AppImage and `nosuid` mounts.
- Keep the recovery window available after Quit or Disconnect when cleanup fails, and disable Connect until cleanup succeeds.
  Retry remains available for retryable failures. Unverified engine exit requires manual recovery.
  A verified refusal from another live anti-DPI owner does not trigger cleanup of that owner's rules.
  Tray status follows cleanup state without duplicate error notifications.
- Keep the window responsive while workspace, routing, and subscription edits are written, and report a failed write instead of showing it as saved.
- Roll back helper privilege changes on Arch when capability verification fails.
- Reject unverified downloads before either release installer changes the install prefix.
- Reset cached settings when repairing a broken settings file, even if the file is already gone.
- Keep saved anti-DPI strategies when an edit contains multiple blank lines, and translate the remaining capability messages.
- Save NFQUEUE number changes made with the spinner controls.

## [0.21.0] - 2026-11-19

### Added
- Confirmed in-app operator recovery for leftover TUN state, with elevated forced cleanup and journal removal only on success.
- TUN sessions without an IPv6 tunnel address resolve IPv4 only, so the tunnel never selects an IPv6 egress.

### Fixed
- DNS suffixes stored in sing-box leading-dot form no longer abort config generation; imported profiles are healed on load.
- Xray DNS servers are emitted as a bare host with a separate port, and DoT/DoQ downgrade to DoH, matching how xray parses DNS addresses.
- Recreated TUN device indexes are named in the refusal, and reserve failures include the operator recovery command.
- Forced TUN recovery also clears the `v2ray-rs-own` reservation dummy.
- The provider-profile row title renders its ampersand.

## [0.20.13] - 2026-11-19

### Fixed
- Route-helper stderr detail is included in TUN routing failure messages.
- Recovery refuses to report success while unowned TUN routing state remains.

## [0.20.12] - 2026-11-19

### Fixed
- Allow more time for slow Ubuntu package downloads in the AppImage release smoke test.

## [0.20.11] - 2026-11-19

### Fixed
- Send SIGTERM to the running application in the AppImage shutdown smoke test.

## [0.20.10] - 2026-11-19

### Fixed
- Use Ubuntu's Azure mirror and bound dependency installation for the AppImage release smoke test.

## [0.20.9] - 2026-11-19

### Fixed
- Fix xray TUN startup with DNS capture when Linux omits the zero firewall mark from its rule dump.
- Run the reservation CLI test in a fresh network namespace and make the route reconciliation test reserve ownership before creating its TUN device.

## [0.20.8] - 2026-11-19

### Fixed
- Install precompiled Russian locales in CI and correct the namespace setup and sing-box capture checks used for routing acceptance.

## [0.20.7] - 2026-11-19

### Fixed
- Release gates fixed for the CI environment: the test container installs gzip so ru_RU.UTF-8 actually generates, pinned geoip and geosite data sit beside xray for rule checks, unprivileged user namespaces are enabled and asserted for routing acceptance, and the routing positive control asserts the invariants current sing-box still guarantees.

## [0.20.6] - 2026-11-19

### Fixed
- The release gates now run with the environment they need: the test container generates the Russian locale, pinned `geoip.dat` and `geosite.dat` are verified and installed beside xray so rule checks load, and the routing acceptance job lifts the unprivileged-user-namespace restriction and asserts it works. No user-visible behavior change.

## [0.20.5] - 2026-11-19

### Fixed
- Republish after the 0.20.4 revision failed the release format and lint gates: formatting and clippy corrections across the changed files. No user-visible behavior change.

## [0.20.4] - 2026-11-18

### Added
- Default profile paths now use D-Bus application activation: a second launch focuses the running window and exits `0`. Directory overrides and buses without a primary instance keep the exit-`75` lock fallback.
- Release acceptance now measures Real Delay through installed xray and v2ray against a local fixture, with bounded lifetimes and a missing-backend failure.

### Changed
- Connection supervision now lives in `v2ray-rs-process` and shares one DNS derivation plan with the backend generators; workspace state is served from in-memory snapshots with serialized persistence.
- Remote URL subscriptions now keep a provider's routing and DNS profile inactive until the per-subscription toggle is enabled; local file and pasted JSON imports keep profiles active. Imported profiles are validated before they can affect runtime config generation.
- Automatic xray TUN routing now requires a versioned ownership journal and a matching kernel reservation. Legacy and ambiguous recovery require explicit operator intervention.
- TUN journals use `tun_session.v1.json`; pending journals must be recovered before downgrading.

### Security
- Subscription fetches now reject private or local initial URLs and DNS answers (loopback, link-local, RFC 1918, CGNAT, benchmarking, unique-local, metadata endpoints) before connecting, and imports are capped at 4,096 nodes per subscription without replacing stored nodes.
- Update `rustls-webpki` to 0.103.16 and `webpki-root-certs` to 1.0.10 to clear the certificate trust advisories RUSTSEC-2026-0382 and RUSTSEC-2026-0383.
- Make both release installers fail closed when `sha256sum` or an expected digest is unavailable, malformed, or mismatched; the prefix and any existing installation stay untouched, including in quiet mode.
- Verify Arch helper ownership and restricted modes before granting `CAP_NET_ADMIN` or the setuid bit, and revoke partial grants when provisioning fails.
- Route HTTP and HTTPS Real Delay and availability probes exclusively through the node's loopback inbound, ignoring ambient proxy variables, and skip egress probes for nodes whose delay test failed.
- Block subscription redirects to loopback, link-local, private, unique-local, unspecified, and `localhost` targets.
- Reject imported TLS nodes that disable certificate verification (`allowInsecure`) with visible warnings instead of importing them.
- Ignore provider DNS outbounds, drop multi-condition or unsupported Xray routing rules whole, and validate imported routing rules, DNS servers, DNS rules, and host overrides.
- Capture IPv6 port-53 DNS under strict xray TUN even without an IPv6 tunnel address, and require effective UID 0 for `--force-legacy` route recovery.
- Validate GeoIP and GeoSite rule-set tags before using them in cache paths or download URLs.
- Redact sensitive transport headers and tokenized DoH/H3 server URLs in the config preview, and preserve the reveal toggle across Refresh.
- Restrict `v2ray-rs-run` to an explicit session-variable allowlist and verify real, effective, and saved UID/GID plus cleared supplementary groups after the drop.
- Ship `v2ray-rs-run` without the setuid bit in package archives and apply `root:v2ray-rs` `4750` only in install hooks; create `v2ray-rs-bypass` during privileged setup and skip the wrapper in user-local installs.

### Fixed
- sing-box no longer points `default_domain_resolver` or a hostname DNS server's `domain_resolver` at a DNS server that detours through the proxy; when no direct IP-literal server exists it emits a generated bootstrap resolver (a local resolver without TUN, a direct-dialed DoH server at `1.1.1.1` under TUN, where the OS resolver would reach the tunnel). Effective DNS reports the same entry.
- Concurrent latency, Real Delay, egress, and availability updates serialize on one workspace lock instead of clobbering sibling samples; connect-time pruning only writes when it drops a node and never blocks connecting.
- Custom routing presets whose names slug to the same file no longer overwrite or shadow each other; directory-override instances run beside a default-profile instance, the instance lock publishes its holder PID, and tray items are scoped per profile.
- TUN failover no longer tears down the route session a replacement candidate adopted; `xray-up` reconciles the optional 8998/8999 policy rules to its flags and prunes stale journal entries; the UI releases parked fail-closed routes on aborted preflight or non-TUN switches and keeps probes suppressed through `Starting`, `Stopping`, and any state with a TUN journal.
- The AppImage installer names `install.sh` for the system-wide tarball path and survives an unset `USER`; release `Metadata` fails on Arch `pkgver` drift; published `PKGBUILD`/`PKGBUILD-bin` assets carry verified SHA-256 digests instead of `SKIP`.
- Treat a sub-millisecond v2ray observatory average as a valid delay sample and keep a delay observed in an earlier poll instead of letting a later poll overwrite it with a missing value.
- Preserve the `v2ray-rs` group and `v2ray-rs-bypass` user across Arch package removal so a reinstall keeps their UID, GID, and memberships, and report any helper cleanup that fails.
- Resolve TUN proxy hostnames lazily per candidate, pre-pin at most eight candidates before strict xray routing, reuse last good pins under parked routes, and cancel lookups and pin probes when Stop arrives.
- Batch Real Delay and availability probes into groups of at most 64 nodes, reuse one observatory gRPC channel, stop polling once every tag reports, and bound Clash API response bodies.
- Flush debounced settings on Preferences close and quit, keep editor dialogs open with inline validation, preserve unset DNS ports and exact host overrides, and initialize the wizard from loaded settings without a redundant backend scan.
- Write `backend.pid` atomically and verify process identity through `/proc` fallbacks when the executable link is inaccessible.
- Store the geodata autocomplete index under the cache directory and give non-ASCII preset names distinct filenames.
- Skip the `StatusNotifierWatcher` hide when no host is registered, resync the tray after broadcast lag, and run icon cache updates off the GTK thread.
- Refuse concurrent route collisions without adopting foreign resources into TUN ownership.
- Renew completed TUN session identity on explicit restart.
- Retain malformed recovery records and refuse cleanup after boot, namespace, device, or session identity changes.
- Verify sing-box routing state is absent before reporting a clean stop, without deleting unverified resources.
- Report route cleanup failures and retain pending TUN recovery across launches.
- Keep subscription identities attached to unchanged connection settings after reordering.
- Bound local subscription imports and exclude HTTP response bodies from routine errors.
- Preserve generated configuration when saved routing rules cannot be loaded.
- Reset cached latency samples when a subscription's connection settings change.
- Validate DNS rule matchers consistently across core, JSON import, and Preferences UI, reject wildcards in exact `Domain Full` rules, support `*.` wildcards in `Domain Suffix` rules, and show accurate matcher prefixes and `sing-box` TUN exclusions in Effective DNS scopes.
- Retire a finished TUN journal from a previous boot instead of blocking every later start, and keep an unfinished journal across an unrelated clean stop.
- Require display-backed CI tests, installed proxy backends, and isolated routing acceptance before release publication.
- Pin backend and packaging downloads and verify their SHA-256 digests before use.
- Run containerized release steps under Bash so pinned downloads and the glibc floor check actually execute.
- Pass the observed TUN device identity to xray route setup as well as teardown.
- Format custom UDP DNS ports and bare IPv6 literals correctly, emitting `udp://` addresses for xray and v2ray.
- Validate FakeIP CIDR address families, reserved DNS server tags, and TUN-derived DNS fields even when DNS is disabled.
- Register `route.rule_set` entries for DNS GeoSite rules, preserve `DomainKeyword` and `DomainFull` in derived DNS rules, and refresh cached sing-box `.srs` files on scheduled and manual updates.
- Keep an unrestricted DNS server available when TUN excluded domains need their own scoped resolver.
- Skip unverified TLS nodes in xray Real Delay probes and refuse `via_node` detours into disabled subscriptions.
- Parse `xhttp` and `splithttp` URI transports, reject unknown transports, normalize bracketed IPv6 hosts, percent-decode VLESS and Trojan credentials, keep Trojan TLS on by default, and bound VMess payloads and ports.

## [0.20.3] - 2026-10-18

### Added
- `install-appimage.sh`, a user-local installer for the AppImage: it installs
  the image to `~/.local/bin/v2ray-rs.AppImage`, extracts the desktop entry
  and icons from the image and repoints `Exec=` at the installed path, and
  supports `--uninstall`, `--version TAG`, and `--no-modify-path`. It never
  runs `sudo` and does not create the `v2ray-rs` group or the `v2ray-rs-bypass`
  user, so TUN mode still needs the in-app grant plus group membership.

### Fixed
- The AppImage release check now runs on a host below the GTK build floor with
  only the GTK runtime libraries installed, and asserts that the bundle carries
  the GTK and Pango libraries it is contracted to bundle. It previously ran
  inside the build container, whose own build dependencies satisfied any
  missing library, so the check could not fail and shipped a bundle whose
  completeness it never tested.
- The AppImage is no longer described as self-contained. It relies on the
  host's base font and rendering stack, which the AppImage excludelist
  deliberately omits because bundling it is documented to break the image on
  some distributions.

## [0.20.2] - 2026-10-18

### Fixed
- A failed TUN teardown now ends in an error state instead of a clean
  disconnect, and keeps the session marker so the next startup can remove
  leftover strict-routing rules; a failure to write that marker now aborts
  the connection before any config write or backend spawn.
- Orphan cleanup failures stop connection setup instead of being ignored,
  and the orphan SIGKILL re-checks process identity so a recycled PID is
  never signalled.
- Subscription probes apply latency, Real Delay, and availability results by
  node identity, so moving or refreshing nodes during a probe no longer
  attaches results to the wrong node; duplicate refreshes are suppressed and
  a clean refresh reports completion.
- Real Delay, ping, and subscription refresh work share bounded concurrency
  instead of spawning one task per node.
- Preferences report rejected TUN exclusions and failed mutations instead of
  closing silently, and a stale backend validation result can no longer
  overwrite a newer selection.
- TUN address fields reject the wrong address family, and backend version
  discovery is time-bounded so a hung binary cannot stall the wizard.
- Subscription add and refresh failures no longer print node UUIDs or
  proxy passwords in the message or the log; only the scheme, host, port,
  and line index are shown.
- Onboarding no longer imports a subscription after Skip, and a save
  failure while finishing setup is visible instead of silently ignored.
- The log view applies backend output in bounded batches, so a
  debug-level session no longer floods the UI queue one line at a time.
- Geodata downloads are size-capped while streaming and refuse a
  redirect that downgrades to plaintext.
- TUN teardown targets the device identity the app created, and the
  architecture notes now state the real guarantee: the `v2ray-rs` group
  is the authorization boundary for the route helper.

### Security
- Updated `rustls` to 0.23.46 and `h2` to 0.4.16, clearing the reachable
  RUSTSEC-2026-0285, -0349, and -0258 advisories.
- Updated `notify-rust` to 4.18.2, whose Windows notification backend no
  longer depends on `quick-xml`, removing RUSTSEC-2026-0194 and
  RUSTSEC-2026-0195 from the dependency graph.
- Subscription and Real Delay fetches refuse a redirect that downgrades to
  plaintext, so a credential-bearing subscription body cannot be steered
  onto an unencrypted hop. CI now fails on a new dependency advisory.

## [0.20.1] - 2026-10-17

### Fixed
- sing-box TUN mode now excludes the host's directly attached interface networks from the tunnel route, so Docker bridge and LAN return traffic is no longer captured.
- xray TUN setup now reports the real helper blocker instead of always asking for a re-login, and the preferences page shows the same readiness state the startup path enforces.
- TUN privilege grant now refuses unsafe helper/backend/wrapper targets and verifies the installed result instead of reporting success from the exit status alone.

## [0.20.0] - 2026-10-12

### Added
- A Real Delay probe session also determines each tested node's egress
  address and location: the probe config gains one loopback HTTP inbound
  per tested node routed exclusively to that node's outbound, and the
  runner asks an IP-echo endpoint through it. The sample is persisted in
  the latency snapshot next to the delay, and node rows show the last
  known exit as `address · exit: <location> · <egress address>`, so
  same-named nodes from differently-transported subscriptions become
  distinguishable by measured egress.
- Check Availability probes the selected nodes' built-in service checks
  (NotebookLM, Gemini) through each node's own tunnel and records a
  per-service verdict — available, blocked, or unknown — with a
  checked-at time in the latency snapshot. A results view lists the
  verdicts, and a blocked verdict is annotated with the node's last
  known egress, making per-service exit-IP rejections visible instead of
  inferable.
- A connect candidate whose captured backend output contains the REALITY
  auth-rejection signature (`REALITY: received real certificate`) fails
  with a classified cause — the server rejected REALITY authentication,
  the subscription's keys may be stale — at most once per candidate, and
  the failure report offers a refresh of the subscription owning the
  node, at most once per connection per subscription.

### Fixed
- Startup abort under GTK 4.24: the app icon's unused Inkscape filter
  definitions carried `feTurbulence` with an `in` attribute, which
  GTK's built-in SVG renderer rejects with a fatal assertion while
  parsing the icon, taking the whole process down. The dead filter
  definitions are stripped (rendering is pixel-identical), and an
  installed user-local icon that drifted from the bundled resource is
  refreshed instead of shadowing fixed icons forever.

## [0.19.1] - 2026-09-19

### Fixed
- The TUN capability gate tests pass when the suite runs as root, where the
  capability probe is skipped by design.

## [0.19.0] - 2026-09-19

### Added
- Preferences → System → Diagnostics sets the backend log level (`error`,
  `warning`, `info`, `debug`; default `warning`) and a Connection log switch
  for xray/v2ray.
- Known backend deprecation and security warnings, such as xray's REALITY
  `potential MITM or redirection`, raise a toast once per warning per
  connection.
- Network, TUN, and DNS preference rows note which backends honor a setting:
  the idle timeout applies to v2ray and xray, the WebSocket ping interval to
  xray only, the DNS server detour takes effect on xray only while TUN is on,
  and `native` and `disabled` DNS hijack modes both leave DNS uncaptured.
- A DNS server whose address is a loopback, private, link-local, or unique-local
  IP literal and whose queries the active backend sends through the proxy is
  called out: an inline warning in the server dialog, the same warning on its
  row and in the primary list, and one log line per flagged server at config
  generation. Saving and connecting stay allowed. The IP strategy row also
  notes that the Prefer options query only the preferred address family on
  xray and v2ray.

### Changed
- Keyword routing rules containing `*` are rejected with an explanatory
  validation error: a keyword is a plain substring, and wildcard suffixes
  belong to the Domain rule type.
- Stored routing and DNS keyword rules that fail validation (for example a
  legacy `*.ru` keyword) load unchanged, but their rows are marked invalid
  with the validation error as the subtitle until edited or deleted.
- Routing rules, custom DNS rules, derived DNS domain lists, and TUN exclusions
  whose domain starts with `*.` now emit the bare name — `domain:google.com`
  on xray/v2ray, `domain_suffix` on sing-box — which every backend already
  treats as matching the domain and its subdomains. Keyword and full-domain
  matchers are unchanged.
- A DNS server whose protocol is downgraded for the selected backend (DoT,
  DoQ, or H3 on v2ray; H3 on xray) is emitted with the DoH default port
  instead of the port set for its original protocol.
- Excluded routes with prefix length 0 (such as `0.0.0.0/0`), or more than 256
  of them, are refused. A list over 256 entries must be trimmed in
  `settings.toml`.
- The xray/v2ray access log is off by default. Turn on the Connection log
  switch to restore it.
- The sing-box log level follows the backend log level setting.
- The `session` record in `backend.log` states the host's UTC offset as
  `utc_offset=±HH:MM`.

### Fixed
- xray/v2ray TUN excluded domains are emitted as `domain:<name>` suffix
  matches instead of unprefixed names, which the backend read as substring
  matches — an excluded `wb.ru` also matched `xwb.ru.example`, and a `*.`
  pattern matched nothing at all.
- A `settings.toml` whose `[dns]` table omits `enabled` now loads with the rest
  of the file intact instead of discarding every setting in it. An explicitly
  present `servers` list is taken as written, including an empty one; the
  default servers apply only when the key is absent.
- On xray TUN, excluded routes now bypass the TUN device, including DNS
  capture on port 53.
- Terminal color escapes are no longer written to `backend.log` or shown on
  the logs page.
- Backend lines printed during startup now reach the logs page.
- Auto-derived DNS rules skip a routing rule whose `remote` or `domestic`
  server tag is missing, with one warning per skipped tag and a count summary;
  sing-box derived TUN DNS keeps the cache and client subnet settings; the DNS
  preferences rows explain which routing-derived rules were skipped.

## [0.18.0] - 2026-09-12

### Added
- The app keeps a rotating log file (`v2ray-rs.log` under `<state_dir>/logs/`)
  mirroring its log records, with the level selectable via `V2RAY_RS_LOG`
  (`trace`, `debug`, `info`, `warn`, `error`; default `info`).
- Backend output is mirrored to a rotating `<state_dir>/logs/backend.log`:
  every stdout/stderr line the backend prints, route-helper output, a
  `session` record per launch (backend, probed version, node, TUN state) and
  an `exit` record per exit (code or signal, whether the stop was requested,
  crashes in the restart window, last output line), so a crash stays
  diagnosable after the fact.
- Geodata refresh and subscription auto-update failures now surface one
  failure toast per failure streak instead of one per failed attempt; a
  success clears the streak.

### Changed
- **BREAKING:** under xray TUN with `strict_route` on, which is the default,
  IPv6 is refused unless an IPv6 tunnel address is set, and the host has no
  connectivity outside the tunnel while a session reconnects. Set an IPv6
  address, or turn `strict_route` off, to get the previous behavior. Hosts with
  IPv6 disabled need neither. `strict_route` now applies to xray as well as sing-box: the route helper adds
  a fail-closed fallback, so traffic stops rather than leaking out the real
  interface when the tunnel device goes away.

### Fixed
- Disconnect during a crash respawn or during a start now always ends
  Disconnected, instead of leaving the state stuck.
- Failing over to the next node no longer drops the connection handle, so the
  app no longer loses track of a connection that is still coming up.
- A respawn that fails after a crash is retried within the crash budget
  instead of ending the session on the first failure.
- Route helper calls time out after 10 seconds, and their output reaches the
  log.
- Disconnect is available while connecting.
- xray configs no longer carry `freedom.domainStrategy`. Xray-core 26.9.8 and
  later deprecate it and copy it over the direct outbound's socket strategy, so
  under TUN direct dials resolved both address families regardless of the DNS
  strategy. The direct outbound now follows the configured DNS strategy.
- A TLS node with certificate verification turned off no longer stops xray from
  starting. Xray-core 26.6.22 and later reject `allowInsecure`; such a node is
  now skipped for xray with an error naming it, and connection planning moves on
  to the next candidate. The v2ray backend is unchanged.
- Apply & Restart and an automatic reconnect keep the directly chosen node.
- Editing TUN, idle-timeout or heartbeat settings while connected raises the
  restart banner.
- Saving Preferences no longer rolls back the last successful node.
- A manual Connect cancels a pending automatic reconnect.
- Log lines from a replaced connection no longer appear.

## [0.17.4] - 2026-09-04

### Fixed
- A DNS server set to a "direct" detour no longer produces a sing-box config
  that refuses to start. The backend rejects a DNS server detoured to an
  outbound that carries no settings, and validation accepts it, so the failure
  only appeared on connect. A direct detour is now expressed by omitting the
  field, which is what the backend asks for.
- sing-box carries the connect-time host pin on every path, not only when the
  DNS feature is on, and a proxy node whose hostname is pinned resolves from
  that pin at dial time. Dial-time resolution does not consult the DNS rules,
  so the pin previously sat in the config unused while the proxy's own hostname
  was resolved through the proxy being dialed.

## [0.17.3] - 2026-09-03

### Fixed
- Applying a DNS provider preset no longer aborts the app. The preset dialog
  drove the strategy row while the settings were still borrowed, and the row's
  own handler re-entered that borrow. Programmatic widget updates on the DNS
  page now run with the handlers suppressed, and the preset also syncs the
  master switch it turns on.
- xray with TUN can resolve its own proxy hostname again. With the DNS feature
  off, the derived DNS plane dropped the connect-time host pin, so the only
  resolver was reachable through the proxy it was resolving. The pin now reaches
  every xray TUN config, and a bootstrap resolver scoped to the proxy and DNS
  server hostnames leaves through the direct outbound — plain UDP first, DoH
  second, since each transport is blocked on some of the networks this runs on.
- xray honors a `direct` detour on a DNS server, and the server dialog keeps the
  choice for xray. Excluded domains bind to that server on both backends
  instead of the first proxied one.
- Kernel-side DNS capture follows the generated config: it stays off when a
  hostname node has no override xray can answer with, and the route helper is
  configured from the same effective settings the config came from.

## [0.17.2] - 2026-08-27

### Fixed
- The AppImage release job now installs `xauth`. `xvfb-run` needs it and the
  `xvfb` package does not pull it in, so the windowed smoke test aborted before
  it could start the app. v0.17.0 and v0.17.1 were tagged but never published
  for this and the `dpkg-dev` problem below; the 0.17.0 entry describes what
  first ships in 0.17.2.

## [0.17.1] - 2026-08-27

### Fixed
- The AppImage release job now installs `dpkg-dev`. `linuxdeploy-plugin-gtk`
  shells out to `dpkg-architecture` to pick the multiarch library directory and
  aborts without it, which failed the AppImage build and, with it, the release
  and AUR jobs. v0.17.0 was tagged but never published for this reason.

## [0.17.0] - 2026-08-27

### Added
- Prebuilt release artifacts and a `curl | sh` installer. The GUI ships as a
  tarball built against glibc 2.41, GTK 4.18, and libadwaita 1.7 — the floor the
  app already required — so it runs on Debian 13+, Ubuntu 25.04+, Fedora 42+,
  and Arch. The two privileged helpers are statically linked against musl and
  carry no runtime dependency at all. The installer verifies the release
  checksum, refuses to unpack onto a host whose GTK is too old, installs under
  `$HOME/.local` by default, and prints the privileged TUN setup commands rather
  than running them.
- An AppImage bundling GTK 4.18 and libadwaita, for distributions below that
  floor.
- TUN mode now works from the AppImage. An AppImage is mounted `nosuid`, so the
  route helper could never hold `cap_net_admin` where it sits; **Grant TUN
  privileges** now installs it to `/usr/local/lib/v2ray-rs/` in the same
  elevation and grants it there. The helper is streamed to the elevated process
  on stdin rather than copied by it, because the kernel gives root no exemption
  from FUSE's owner-only access rule and a copy under `pkexec` would fail on the
  AppImage's own mount. It is restricted to a dedicated `v2ray-rs` system group,
  matching the distribution package, so the grant asks you to log out and back
  in once. The trigger is the mount refusing file capabilities rather than any
  AppImage detection, so the same path covers a hardened `nosuid` `/home` or a
  USB stick. The setuid bypass wrapper is deliberately excluded from the
  AppImage: it requires a system user only a distribution package creates.
- `v2ray-rs-bin` on the AUR, installing the prebuilt tarball instead of
  compiling. It conflicts with `v2ray-rs` and shares the same install hook, so
  the privileged helper setup is identical either way.
- `make dist` builds the release tarball and its checksum locally.

### Fixed
- `v2ray-rs --help` and `--version` now print to stdout and exit 0. Both were
  routed through the startup-failure path, so help text went to stderr behind a
  "startup failed" prefix and the process exited 1.
- Translations are now installed. The `en_US` and `ru_RU` catalogs were built
  and committed but shipped by neither the Arch package nor the Debian metadata,
  so every packaged install silently fell back to untranslated strings.

### Changed
- Release builds are now optimised with thin LTO, a single codegen unit, and
  stripped symbols.
- `make release` no longer passes `-C target-cpu=native`, which produced
  binaries that could not run off the machine that built them.

## [0.16.1] - 2026-08-17

### Fixed
- Under xray TUN, the excluded routes and domains now take precedence over the port-53 hijack rule. Xray applies the first matching routing rule, and the hijack was emitted first, so it swallowed every query — including the ones aimed at an excluded resolver. That made the exclusion useless in the case it exists for: a split-horizon corporate resolver reachable only over a separate VPN, holding internal records no public resolver can answer. Names in those zones resolved to nothing while the resolver itself stayed reachable on every other port, and a corporate VPN whose endpoint hostname had to be looked up before its tunnel existed could fail to connect at all.

## [0.16.0] - 2026-08-16

### Added
- A routing rule can now name the node that carries it. Proxy rules gained a "Via node" picker, so destinations that hold connections open for a long time can use one provider while everything else keeps using the connected node — useful when a provider tears down idle streams sooner than the traffic can tolerate. A pinned node that has since been deleted or disabled falls back to the connected node instead of failing the connect.
- WebSocket ping interval setting for xray (`wsSettings.heartbeatPeriod`), off by default. Holds NATs and middleboxes open on idle ws tunnels; it operates on the transport, so it does not affect an idle timer at the far end of the proxy hop.

### Changed
- xray TUN mode now steers port-53 traffic into the tunnel's routing table, so a resolver on the local subnet stops being the one destination the tunnel never sees. Previously the policy rule that keeps LAN routes working also carried DNS, so a `nameserver` pointing at the router meant every name the host looked up was resolved outside the tunnel and the app's DNS settings applied to nothing but the proxy's own lookups. The rules exclude the proxy's marked sockets, and they resolve to the tunnel table, so if the app dies the entries stop matching anything and DNS falls back to normal instead of blackholing. Applies when TUN is on and DNS hijack is set to `hijack`.
- The TUN DNS hijack rule now covers TCP as well as UDP, so a resolver falling back to TCP on a truncated answer does not get a different view of the world.
- Under TUN, node hostnames are pinned to their resolved addresses in `dns.hosts` at connect time and outbounds dial with `sockopt.domainStrategy`, so the backend resolves its own server through its built-in resolver rather than the OS one. Left as-is, that lookup goes out on an unmarked socket — the kind the tunnel captures — so it would be sent into the tunnel it is trying to establish. Xray's documentation recommends this pinning for transparent-proxy setups. DNS capture stays off for any connect where a node could not be pinned, so an unresolvable host degrades to the previous behavior instead of deadlocking.
- Multiple `dns.hosts` entries for one domain now emit as an address array instead of the last one silently winning.
- xray DNS servers scoped to a domain list now set `skipFallback`, and an unrestricted resolver is appended when every configured server is scoped. Previously a region-scoped resolver also answered for every domain it was never meant to see.
- WebSocket outbounds emit the dedicated `wsSettings.host` field instead of `headers.Host`, which xray 26 warns about on every start and has slated for removal.

### Fixed
- Reconnecting quickly could leave a running backend with no tunnel while the UI reported Connected. Disconnect clears the connection handle before teardown has run, so a following Connect started setting up while the previous session was still tearing down — and since the route helper deletes devices by interface name and policy rules by fixed priority, with no session identity, that teardown removed the new session's rules rather than its own. Connection setup and teardown now run under one lock, and the startup route-recovery pass takes it too instead of racing an early Connect. Terminal state from a superseded connection is also ignored, so it can no longer clear the handle of the connection that replaced it.
- The TUN "DNS hijack" setting was greyed out on the xray backend even though both generators act on it.
- The WebSocket ping interval is now marked and gated as xray-only rather than offered on backends whose generators ignore it.

## [0.15.0] - 2026-08-04

### Added
- Subscriptions can now be a JSON config-bundle — the format v2RayTun, v2rayN and v2rayNG export, and the shape many providers subscribe to: an array of complete backend configs, one per node, sharing a common `routing`/`dns` block. Adding a subscription accepts a paste of this JSON directly (spilled to `data_dir/subscriptions/`, never inlined into `subscriptions.json`) in addition to a URL or file, and a `v2raytun://import/` deep link is unwrapped automatically. The provider's routing and DNS import as a profile scoped to that subscription — never merged into the app's own routing rules or DNS config — and apply automatically when a node from that subscription is active; a per-subscription switch turns it off in favor of the app's global rules. A refresh preserves that toggle instead of silently re-enabling the profile.
- `xhttp` transport support for VLESS/VMess (xray and v2ray only — sing-box has no xhttp upstream, so a node using it on that backend fails config generation with a clear error naming the node, instead of connecting silently wrong).
- Routing rules gained `Protocol` (sniffed-protocol match, e.g. block BitTorrent), `Port`, `Network`, `DomainKeyword`, and `DomainFull` matchers, closing the gap between what provider-exported routing configs commonly express and what the app could represent.

### Changed
- A `Domain` routing rule now matches a domain and its subdomains on xray/v2ray (`domain:` prefix) instead of any substring occurrence — it already matched that way on sing-box. The bare-substring case is still available, explicitly, as the new `DomainKeyword` matcher.

### Fixed
- sing-box no longer fails to start when a configured DNS server (the app's own or an imported profile's) is addressed by hostname rather than IP literal — the common case for public DoH, e.g. `https://dns.google/dns-query`. Such a server can't resolve itself; the generator now adds a local bootstrap resolver and points every hostname-addressed server at it.
- An imported or hand-written routing rule matching GeoIP `private` no longer makes sing-box try to download a rule-set file that doesn't exist (v2fly/xray bundle RFC 1918 ranges as a `private` GeoIP category; SagerNet's sing-geoip mirror ships no such file). It now generates as `ip_is_private`, sing-box's own equivalent, which needs no download at all.
- A subscription's imported profile — or a routing-rule edit referencing a GeoIP/GeoSite category the app hadn't cached yet — is now included in what gets pre-fetched before connecting. Previously only the global routing rules were scanned, so a subscription bringing new categories (a provider's own GeoSite-based rules, for instance) hit sing-box's synchronous, FATAL-on-failure startup fetch for all of them at once instead of using cached data.

## [0.14.0] - 2026-07-19

### Added
- sing-box geodata is now app-managed as per-tag binary rule-set (`.srs`) files instead of the dead `geoip.db`/`geosite.db`, which sing-box has been unable to read since 1.12. The app downloads only the GeoIP/GeoSite tags referenced by the current routing rules into `cache_dir/geodata/rule-sets/` on the existing refresh paths (startup, scheduled, and manual **Update Now**), and the generated config points each cached tag at its local file (`type: "local"`), falling back to `type: "remote"` for tags not yet fetched — so once rule-sets are primed, a cold start with GitHub blocked no longer needs the network. Stale `.db` files are deleted on the next refresh.

### Fixed
- sing-box no longer fails to start when `raw.githubusercontent.com` is blocked or throttled. Remote rule-sets dropped the forced `download_detour: "direct"` — sing-box now fetches them through the proxy outbound, its own default — and configs referencing rule-sets enable `experimental.cache_file`, so every start after the first successful fetch passes rule-set initialization offline. `store_fakeip` is set when FakeIP is on, keeping fakeip mappings valid across restarts.
- xray TUN mode no longer trusts the operating-system resolver, whose poisoned answers for blocked domains landed in `geoip:ru → direct` and got the connection reset by DPI (`proxy/tun: connection reset by peer` / `connection was refused`, dropped API streams). With TUN on, the config always carries a DNS section — derived DoH via the proxy when the DNS feature is off — xray's built-in resolver queries are tagged and routed through the proxy, and the `direct` outbound resolves via that resolver (`domainStrategy: UseIP`) instead of the OS at dial time.
- The TUN "DNS hijack" setting now works on xray: TUN-captured plaintext DNS (udp/53) is answered by xray's built-in resolver via a `dns` outbound. On sing-box it also applies with the DNS feature off, via the same derived DNS section.
- Starting TUN with an xray older than 26.1.13 (no `tun` inbound) now fails with a clear versioned message instead of an opaque config-test error. xray 26.1.13–26.6.22 additionally logs an advisory at TUN start: those releases can crash (`panic: Net: Unknown address type.`, upstream Xray-core #6364) when a connection through the tunnel closes quickly — each crash drops the tunnel until the automatic restart — and the fix ships in Xray-core 26.6.27.
- `instance.json` reports the running build's version instead of the version that first created the profile.
- Legacy `generated/` and `geodata/` directories under the data dir are actually migrated now (the relocation previously failed every start because the destination directory was never created) and credential-bearing leftovers are removed once the new location is in use.

## [0.13.1] - 2026-07-11

### Fixed
- CI `test` job no longer fails at dependency install. `sing-box` is not in the official Arch repositories, so `pacman -Syu … sing-box` aborted with `target not found`; the binary is now fetched from the SagerNet GitHub release into `PATH`, letting the `sing-box check` config test run instead of silently skipping.

## [0.13.0] - 2026-07-11

### Fixed
- Generated sing-box configs now pass `sing-box check` on 1.12/1.13 instead of being rejected on launch. The TUN inbound no longer emits the legacy `sniff`/`dns_mode` fields (removed in sing-box 1.13.0) — sniffing and DNS hijacking are now expressed as route rules. DoH servers send `path` as a string instead of an array, static host overrides use the current `predefined` field and are actually consulted via a DNS rule, and `route.default_domain_resolver` is set whenever DNS is enabled, which sing-box now requires with more than one server. A DNS server's `detour` (previously the placeholder `"proxy-0"`, which never matched a real outbound tag) now resolves to the actual first proxy outbound. FakeIP moved off the legacy top-level `dns.fakeip` block onto the fakeip server entry itself, with a DNS rule routing A/AAAA queries to it instead of setting it as the default resolver (which sing-box now rejects).
- DNS settings can no longer be saved enabled with zero servers configured, which produced an unusable config since FakeIP alone cannot answer real queries.
- "Apply & Restart" and switching the auto-resolve strategy while connected now actually reconnect. The disconnect handler cleared the pending-reconnect flag before it was read, so both flows silently stayed disconnected until a manual Connect.
- When a crashing node exhausts its restart budget mid-session, the connection now fails over to the next candidate in the resolved list instead of giving up; the summarized error only surfaces after every candidate has failed.
- A connection error now carries the backend's own last log line (e.g. the actual xray startup failure) instead of just "process exited with code N", and log readers drain the pipes on exit so that line isn't lost.
- The generated config is validated with the backend's own checker (`sing-box check`, `xray run -test`, `v2ray test`) before spawning, so a rejected config fails fast with the real reason instead of burning the crash-restart budget on instant exits.
- Clicking Disconnect while a connection is still starting no longer flips the UI back to "Connected" against a dead session; the stop is honored as soon as the start attempt settles.
- App startup no longer freezes the window for up to ~6.5s while reaping an orphaned backend and recovering leftover TUN routes; both now run in the background.
- A corrupt TUN session marker is logged and discarded instead of silently disabling the route-recovery pass on every subsequent launch.
- Subscription fetches no longer retry permanent failures. A 404, 401, malformed URL, or bad request now fails immediately instead of wasting up to 7s on exponential backoff; transient errors (HTTP 408/429/5xx, connection/timeout) keep the existing retry envelope.

### Added
- Idle connection timeout setting (Network → Proxy Ports, default 600s). Generated xray/v2ray configs now set `policy.levels.0.connIdle` accordingly; previously every config ran with the backend's stock 300s, which silently killed long-idle streams such as SSE/streaming API connections.
- Subscriptions and nodes can now be edited while connected — toggles, reordering, and adding no longer require disconnecting first. Changes are persisted immediately and the existing "Configuration changed" banner offers Apply & Restart; the running session is untouched until then.
- The currently connected node is marked with a "Connected" tag in the subscription and manual node lists.

### Changed
- Changing the auto-resolve strategy or the "Use Real Delay for Lowest Latency" toggle while connected now raises the existing "Configuration changed" banner instead of reconnecting immediately; the new strategy is applied only after clicking **Apply & Restart**. While disconnected, the change is still applied silently.

---

## [0.12.0] - 2026-07-04

### Fixed
- Unstable connections now recover on their own. A backend killed by a signal (out-of-memory, a crash, or an external kill — which reports no exit code) was previously mistaken for a clean stop and left disconnected; it is now treated as a crash and restarted. The in-place restart, which never actually worked because of an invalid state transition, now relaunches without a visible disconnect, with a backoff that grows with recent crashes.
- A crash or give-up is no longer lost behind a burst of backend log output. Log lines and connection-state changes now travel on separate channels, so a busy log can't drop the event that tells the UI the connection died (which left it showing "connected" against a dead backend).
- After the backend exhausts its restart budget, the app retries the whole connection a bounded number of times, re-selecting a candidate, instead of staying disconnected.
- TUN routing state is cleaned up on every path that ends a tunnel — a crash, a failed start, and a give-up — not just a clean disconnect, so host-wide policy rules no longer outlive the device. The recovery marker now survives a crash so leftover state is cleared on the next launch.
- The app no longer freezes while the polkit TUN-privilege dialog is open, nor for up to ~1.5s while reaping a leftover backend on Connect; both now run off the UI thread.

### Security
- `v2ray-rs-netctl` refuses to operate on any interface that is not a TUN device, so a local process can no longer point it at `lo` or a physical NIC to black-hole system traffic, or delete another tunnel's link (`wg0`, `docker0`, ...).
- The one-time privilege grant resolves the route helper and setuid wrapper to absolute paths beside the executable, so a bare name can no longer be resolved against the process working directory by the elevated `setcap`/`chown`/`chmod`.
- The privileged helpers are no longer world-executable. Packaging now creates a `v2ray-rs` group and restricts `v2ray-rs-netctl` (`0750`) and `v2ray-rs-run` (`4750`) to it, so only group members can invoke them.

### Changed
- **TUN mode now requires membership in the `v2ray-rs` group.** After installing or upgrading, run `sudo usermod -aG v2ray-rs "$USER"` and re-login; until then TUN connect fails with a permission error. (Non-TUN proxying is unaffected.)

---

## [0.11.0] - 2026-06-25

### Added
- Per-process TUN bypass for xray: a dedicated `v2ray-rs-bypass` system user, a setuid-root `v2ray-rs-run` wrapper, and a `uidrange` policy rule (priority 8998) programmed by `v2ray-rs-netctl xray-up --bypass-uid`. App-launched tools can exit the tunnel via the *Run with bypass* action in TUN preferences; sing-box already excludes processes natively. Packaging creates the user and installs the wrapper setuid on Arch.

---

## [0.10.2] - 2026-06-23

### Fixed
- Choosing a custom backend path (or finishing the first-run wizard) now verifies the binary's reported identity against the selected backend type instead of trusting the dropdown. This stops, for example, the xray binary from being saved under a "sing-box" selection — a mismatch that fed the wrong-schema config to the backend and crashed it with a nil-pointer SIGSEGV on connect.
- xray TUN mode no longer floods the logs with a `[tun-in -> direct]` connection storm. xray's own outbound sockets are marked (`sockopt.mark`) and the route helper installs policy rules that send marked traffic past the tunnel, so `direct`-routed connections egress the real interface instead of looping back into the TUN device. LAN and link routes are preserved, and the rules are torn down on disconnect and recovery.

---

## [0.10.1] - 2026-06-23

### Fixed
- TUN mode no longer reports "backend lacks CAP_NET_ADMIN" when the backend binary already holds the capability. `getcap` output is trimmed before parsing, so its trailing newline can no longer blank out the capability set and cause every candidate to be rejected. The same fix corrects the Preferences → TUN capability-status indicator.

---

## [0.10.0] - 2026-06-23

### Added
- TUN mode for sing-box and xray: a virtual interface becomes the default route, transparently proxying all system traffic. sing-box self-routes via `auto_route`; xray uses a minimal privileged route helper (`v2ray-rs-netctl`) for the address and split routes. v2ray is excluded (no native TUN).
- `[tun]` settings section (`enabled`, `interface_name`, `mtu`, `address_v4`, `address_v6`, `stack`, `strict_route`, `dns_hijack`, `exclude_routes`, `exclude_processes`, `exclude_domains`) with a TUN preferences page, backend/capability gating, and a system-wide-routing warning.
- One-time TUN privilege grant: `setcap` via `pkexec` grants `cap_net_admin` to the backend binary and the route helper; capabilities are re-checked before each TUN start and re-prompted if lost (e.g. after a package upgrade).
- Route recovery after an unclean shutdown removes a leftover TUN device and flushes stale routes; orphan cleanup now escalates SIGTERM to SIGKILL.

---

## [0.9.0] - 2026-05-31

### Added
- Real Delay latency probes for sing-box with Clash API and xray/v2ray with native ObservatoryService gRPC.
- Per-node Real Delay persistence, badges, sorting, and optional Lowest Latency strategy integration.
- Real Delay settings for test URL, timeout, enable/disable, and Lowest Latency usage.
- Isolated probe backend runners and loopback-only probe configs for sing-box, xray, and v2ray.

### Fixed
- Real Delay availability now refreshes when the backend type or binary path changes.
- Hung or stale Real Delay probes no longer keep the subscriptions UI stuck in testing state.
- Real Delay preferences are wired to `AppSettings.real_delay` and persist immediately.

---

## [0.8.1] - 2026-05-22

### Fixed
- CI: clippy `field_reassign_with_default` errors in `AppSettings` listen-address tests (use struct-init syntax instead of `Default::default()` + reassignment).
- CI: `rustfmt` violations in `crates/core/src/config/v2ray.rs` and `crates/ui/src/preferences/network.rs`.

---

## [0.8.0] - 2026-05-22

### Added
- `listen_address` setting (default `127.0.0.1`) controlling the inbound bind address for the SOCKS5/mixed and HTTP proxies; surfaced as a Settings → Network entry with validation and a one-shot warning toast when set to a non-loopback address.
- Per-backend regression tests asserting UDP on the SOCKS-capable inbound (v2ray/xray: `settings.udp = true`; sing-box: `mixed` type with no `udp_disabled: true`).

### Changed
- Inbound listen address is now configurable (default `127.0.0.1`) instead of hard-coded; applies to both SOCKS and HTTP inbounds for v2ray, xray, and sing-box.
- `ConfigWriter` defensively validates `listen_address` before generation and falls back to `127.0.0.1` (with a `log::warn`) for malformed values, so backends never start with a broken bind string.

---

## [0.7.4] - 2026-04-28

### Fixed
- Flaky test: add process initialization delay in orphan detection test
- AUR publish: update deploy action to v4.1.3 (fixes `bash: --command` error)

---

## [0.7.3] - 2026-04-28

### Fixed
- CI workflow YAML indentation error preventing all jobs from running

---

## [0.7.2] - 2026-04-28

### Fixed
- Clippy lint violations: collapsible `if let` chains, `&PathBuf` → `&Path`, missing `.truncate(true)` on file create
- Code formatting across workspace

### Changed
- CI workflow: corrected YAML indentation for `fmt` job, changed format check from `cargo check` to `cargo fmt --check --all`

---

## [0.7.1] - 2026-04-28

### Fixed
- CI build failure: add `protobuf` package to Arch Linux container dependencies for `prost_build` compilation

---

## [0.7.0] - 2026-04-28

### Added
- Runtime profiles (`--profile`, `V2RAY_RS_PROFILE` env) with isolated storage for production, development, test, and custom profiles
- Per-directory path overrides via CLI flags (`--config-dir`, `--data-dir`, `--cache-dir`, `--runtime-dir`, `--state-dir`) and matching env vars
- Instance compatibility stamp (`state_dir/instance.json`) — refuses to start when profile, App ID, or schema version mismatch the running build
- Single-instance lock per profile (`flock` on `runtime_dir/v2ray-rs.lock`) — second instance of same profile exits with code 75
- `--reset-instance` flag to wipe a profile's data (production requires `--i-understand`)
- `--install-icons` flag for non-production profiles

### Changed
- PID file moved from `data_dir/backend.pid` to `runtime_dir/backend.pid`
- Generated backend configs moved from `data_dir/generated/` to `runtime_dir/generated/`
- Geodata files moved from `data_dir/geodata/` to `cache_dir/geodata/`
- Latency snapshot moved from `data_dir/latency_snapshot.json` to `state_dir/latency_snapshot.json`
- Legacy files are automatically relocated on first launch (best-effort, logged)
- `V2RAY_RS_DEV` env var is deprecated; use `V2RAY_RS_PROFILE=development` instead
- `AppPaths::from_paths()` deprecated; use `AppPaths::for_profile_in(profile, root)` in tests
- `AppPaths` now exposes `cache_dir()`, `runtime_dir()`, `state_dir()` alongside existing `config_dir()` and `data_dir()`
- Tray icon installation skipped for non-production profiles unless `--install-icons` is set

---

## [0.6.2] - 2026-02-27

### Fixed
- LICENSE file restored to canonical Apache 2.0 text for correct GitHub license detection

---

## [0.6.1] - 2026-02-27

### Changed
- License changed from MIT to Apache 2.0

### Documentation
- CLAUDE.md: documented `models/dns.rs`, `models/resolve.rs`, `config/` module, `AppPaths::new_dev()`, corrected `app.rs` layout description (Paned + Preferences dialog), updated preset list and field descriptions
- OpenSpec specs actualized against implementation: routing-rules, process-lifecycle, dns-configuration, dns-provider-presets, subscription-update, main-window, system-tray
- README.md: updated license badge
- CONTRIBUTING.md: corrected branch name (`master`), project structure (all 5 crates), license reference

---

## [0.6.0] - 2026-02-26

### Changed
- `DnsProtocol` now exposes `default_port()` — eliminates duplicate port table across `singbox.rs`, `preferences.rs`, and `dns.rs`
- `builtin_dns_presets()` refactored via `standard_preset()` helper, reducing ~170 lines to ~30
- `apply_dns_preset()` now drops DNS rules whose `server_tag` no longer exists after the preset replaces servers

### Fixed
- Dead variables `_is_singbox` and `_servers` removed from `preferences.rs`
- DNS providers dialog now closes automatically after a preset is successfully applied
- `DnsValidationError` re-exported from `models` public API

### Tests
- `test_builtin_dns_presets_count` strengthened to `assert_eq!(8)` from `>= 8`
- Added `test_apply_dns_preset_clears_orphaned_rules` to verify preset application passes `validate()`

---

## [0.5.3] - 2026-02-22

### Fixed
- CI formatting: stray blank line in `resolve.rs` after `Default` impl removal

---

## [0.5.2] - 2026-02-22

### Fixed
- Clippy `collapsible_if` in `xray.rs`: collapse nested `if let` into a single `&&` chain
- Clippy `derivable_impls` in `resolve.rs`: replace manual `Default` impl with `#[derive(Default)]`
- Clippy `clone_on_ref_ptr` in `app.rs`: replace `&[node.clone()]` with `std::slice::from_ref`

---

## [0.5.1] - 2026-02-22

### Fixed
- CI formatting check failure: apply `cargo fmt` to all crates

---

## [0.5.0] - 2026-02-22

### Added
- DNS configuration model (`DnsConfig`, `DnsServer`, `DnsProtocol`) with DoH and plain DNS support
- DNS config generation for all backends (v2ray, xray, sing-box) — enabled via Settings when `dns.enabled = true`
- Routing rule groups: rules carry an optional `group` name (set automatically when applying a preset)
- Group-based routing rules UI: rules grouped by preset name in Preferences → Routing, with per-group "Remove" button
- `geodata_dir` forwarded to `ProcessManager` and exported as `V2RAY_LOCATION_ASSET` / `XRAY_LOCATION_ASSET` env vars on process spawn
- Log viewer buffer cap: trims to 10,000 lines to prevent memory growth on long-running sessions

### Changed
- "RU Direct" preset renamed to "RU Bypass" and expanded with private CIDRs and Russian GeoSite categories (media, retail, gov, mail, entertainment, e-commerce, etc.)
- "Popular AI", "Social Networks", and "Bypass LAN" presets merged into single "Proxy Popular" preset
- Country code validation now accepts extended GeoIP tags (GOOGLE, FACEBOOK, NETFLIX, TELEGRAM, TWITTER, etc.) in addition to ISO 3166-1 codes
- GeoSite category validation no longer requires membership in a hardcoded allowlist — accepts any valid lowercase hyphenated string
- Subscription operations (toggle, rename, move, delete, add) now use atomic whole-file saves via `save_subscriptions` instead of granular per-item persistence
- Xray: removed `security: "xtls"` override — xray-core v1.8+ uses `security: "tls"` with the `flow` field for XTLS vision

---

## [0.4.0] - 2026-02-16

### Added
- Connection auto-resolve: automatically select proxy nodes using configurable strategies (list order, lowest latency, random, last successful, geo-aware)
- Connection status bar in main window showing active node, latency, backend, and strategy
- Auto-resolve strategy selector in preferences (Network → Connection)
- Tray tooltip showing connection details (node, latency, backend, strategy, uptime)
- Tray menu label showing active node name when connected
- Latency snapshot persistence (`latency_snapshot.json`) — ping results survive restarts
- Connection state persistence (`connection_state.json`) — tracks active connection metadata
- `ConnectionPlanner` for ordered candidate resolution with fallback through all enabled nodes
- Last-successful-node tracking for reconnection preference

### Changed
- Connect flow iterates through ranked candidates instead of sending all nodes at once
- Process state events now carry `ConnectionMetadata` through the broadcast channel
- Reconnect on settings change only triggers when auto-resolve strategy changes (not on every save)

---

## [0.3.11] - 2026-02-15

### Fixed
- System tray icons missing on some status notifier hosts: install symbolic icons into the user hicolor theme and update icon cache
- App icon missing in some compositors: set window icon name and install icon cache on startup after registering resources

---

## [0.3.7] - 2026-02-12

### Fixed
- App icon not displayed: resized PNG to match 256x256 icon theme directory
- App icon not displayed: update icon cache after runtime install
- App icon not associated with window: added `StartupWMClass` to desktop entry
- Port settings changes had no effect until manual reconnect: auto-reconnect on settings change

---

## [0.3.6] - 2026-02-12

### Fixed
- AUR build failure: disable LTO to fix `ring` assembly linking (`ring_core_0_17_14__*` undefined symbols)

---

## [0.3.5] - 2026-02-12

### Fixed
- Runtime panic "No provider set": install ring crypto provider before reqwest client creation

---

## [0.3.4] - 2026-02-12

### Fixed
- AUR build failure: replaced `aws-lc-rs` crypto backend with `ring` (fixes linker errors in sandboxed builds)

---

## [0.3.3] - 2026-02-12

### Fixed
- CI test failure: ETXTBSY race on overlayfs (retry spawn on `ExecutableFileBusy`)
- AUR publish failure: `github-actions-deploy-aur@v4` tag doesn't exist (pinned to `v4.1.1`)

---

## [0.3.2] - 2026-02-12

### Fixed
- CI test failure: ETXTBSY race in `crash_detection` test (sync script file before exec)
- AUR publish not triggering after release (GITHUB_TOKEN events don't trigger other workflows)

### Changed
- AUR publish workflow now called directly from release via `workflow_call`

---

## [0.3.1] - 2026-02-12

### Fixed
- CI build failure: added `base-devel` to Arch container packages (fixes `glib-sys` compilation)
- Release build failure: committed `Cargo.lock` for reproducible `--locked` builds

---

## [0.3.0] - 2026-02-12

### Changed
- CI/Release builds inside Arch Linux container (rolling glib >= 2.84 for GNOME 48)
- Updated GitHub Actions: actions/checkout v4 -> v6
- Bumped toml 0.8 -> 1, nix 0.29 -> 0.31, resvg 0.45 -> 0.47, reqwest 0.12 -> 0.13
- Added --locked flag to release build
- Removed .deb packaging from release workflow

### Added
- AUR publishing workflow (auto-publishes PKGBUILD on GitHub release)

### Fixed
- CI failure from cargo fmt violations
- Release build failure (glib 2.84 not available on Ubuntu 24.04)
- All clippy warnings (derivable_impls, collapsible_if, needless_borrows, manual_ok)

---

## [0.2.0] - 2026-02-12

### Added
- GTK4/Relm4 GUI application with libadwaita (`v2ray-rs-ui`)
  - Main window with ViewSwitcher: Subscriptions, Routing, Logs, Settings
  - Connect/Disconnect button with process state tracking
  - Subscription management: add, rename, delete, toggle, reorder
  - Node latency testing (TCP ping) with sort-by-latency
  - Routing rule editor with drag-and-drop reordering and preset dialogs
  - Settings editor for backend, ports, update intervals, language
  - Process log viewer
  - First-run onboarding wizard
  - Toast notifications for status messages
  - i18n support via gettext
- System tray integration via ksni (`v2ray-rs-tray`)
  - FreeDesktop symbolic icons (connected/disconnected/error)
  - Connect/Disconnect toggle, status label, Open Main Window, Quit
  - Desktop notifications on state changes
- Workspace expanded to five crates: core, subscription, process, tray, ui
- Arch Linux PKGBUILD packaging
- Desktop entry file (`v2ray-rs.desktop`)
- Shared config test fixtures (`config/test_fixtures.rs`)
- Shared `outbound_tag()` helper (`config/common.rs`)
- Bounded concurrent TCP pings via `Semaphore` (max 50)
- PID reuse protection via `/proc/PID/cmdline` verification
- Signal-aware exit classification (SIGINT/SIGTERM/SIGKILL vs real crashes)
- Tracked log capture tasks with abort-on-stop

### Changed
- `geodata::needs_update()` accepts `Duration` instead of raw `u64`
- `subscription::update::reconcile_nodes()` delegates to `reconcile_with_counts()`
- Extracted `parse_url_transport()` and `parse_url_tls()` from duplicated parser code
- HTTP user-agent now uses `CARGO_PKG_VERSION` instead of hardcoded `"v2ray-rs/0.1"`
- Replaced 30+ `let _ = persist()` sites with `if let Err(e)` + `log::error!`
- Replaced `Mutex::lock().unwrap()` with `if let Ok(guard)` in UI statics
- Added `#[serde(skip_serializing_if = "Option::is_none")]` to all `Option<T>` proxy fields
- Changed `SubscriptionNode::last_latency_ms` from `#[serde(skip)]` to `#[serde(skip_serializing, default)]`
- Extracted named constants for timeouts, window size, channel capacity, retry limits, and ruleset URLs
- sing-box config uses `rule_set` (remote binary `.srs`) instead of deprecated `geoip`/`geosite` databases

### Fixed
- Panic on `target.parent().unwrap()` in geodata download path
- Potential UTF-8 panic in tray error message truncation
- PID file `kill(pid, 0)` race condition on PID reuse
- Untracked `tokio::spawn` tasks for log capture leaked on process stop
- All signal exits (130/137/143) incorrectly counted toward crash threshold

### Removed
- Dead `status_bar.rs` module (127 lines, unused)
- Duplicate `outbound_tag()` from `v2ray.rs` and `singbox.rs`
- Duplicate test fixture functions from individual config test modules
- Legacy PNG tray icons (replaced by symbolic SVGs)

## [0.1.0] - 2026-02-11

### Added
- Initial release
- Core architecture with Clean Layered Design
- Workspace with three crates:
  - `v2ray-rs-core`: Domain models, persistence, backend detection, routing, config generation
  - `v2ray-rs-subscription`: Subscription fetching and URI parsing
  - `v2ray-rs-process`: Tokio-based process lifecycle management
- Initial project structure and workspace configuration
- Core domain models for proxy protocols (VLESS, VMess, Shadowsocks, Trojan)
- Subscription management with URL and file sources
- Routing rule engine with GeoIP, GeoSite, domain pattern, and IP CIDR matching
- XDG-compliant file persistence with atomic writes
- Backend detection for v2ray, xray, and sing-box
- Geodata manager for GeoIP/GeoSite database updates
- Backend config generation for v2ray, xray, and sing-box
- Async process lifecycle management with crash recovery
- Circular log buffer for process output capture
- Graceful shutdown with SIGTERM/SIGKILL handling
- Built-in routing presets (RU Direct, CN Direct, Block Ads)
- Validation framework for country codes, IP CIDRs, and domain patterns
- Comprehensive test coverage with isolated environments

### Features

**Core (`v2ray-rs-core`)**
- Domain models: `ProxyNode`, `Subscription`, `RoutingRuleSet`, `AppSettings`
- Transport and TLS settings for proxy nodes
- Rule matching: GeoIP, GeoSite, domain pattern, IP CIDR
- Rule actions: Proxy, Direct, Block
- XDG-compliant persistence (settings.toml, subscriptions.json, routing.json)
- Atomic file writes via `tempfile::NamedTempFile`
- Backend binary detection (v2ray, xray, sing-box)
- Backend version extraction and validation
- Geodata management with GitHub release fetching
- Config generation for all three backends
- Routing manager with CRUD operations and rule validation
- Built-in routing presets

**Subscription (`v2ray-rs-subscription`)**
- HTTP subscription fetching with rustls-tls
- Local file subscription reading
- Base64-encoded content decoding
- Multi-line subscription parsing
- URI parsers for VLESS, VMess, Shadowsocks, Trojan

**Process (`v2ray-rs-process`)**
- Async process spawning via `tokio::process::Command`
- Process state machine (Stopped, Starting, Running, Stopping, Error)
- State change events via tokio broadcast channel
- Circular log buffer (10K lines)
- Async stdout/stderr capture and buffering
- PID file lifecycle management
- Orphaned process detection and cleanup
- Graceful stop with configurable timeout
- Crash recovery with backoff (max 3 crashes/minute)

**Testing**
- Comprehensive test coverage
- Isolated temp directory testing for persistence
- Table-driven tests for validation
- Process lifecycle tests
- URI parsing tests

**Infrastructure**
- Rust Edition 2024
- Workspace dependencies management
- Makefile for build automation
- GitHub Actions CI configuration
- CLAUDE.md development guidelines
[Unreleased]: https://github.com/victorzhuk/v2ray-rs/compare/v0.24.0...HEAD
[0.24.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.23.1...v0.24.0
[0.23.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.23.0...v0.23.1
[0.23.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.22.1...v0.23.0
[0.22.1]: https://github.com/victorzhuk/v2ray-rs/releases/tag/v0.22.1
[0.22.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.13...v0.21.0
[0.20.13]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.12...v0.20.13
[0.20.12]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.11...v0.20.12
[0.20.11]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.10...v0.20.11
[0.20.10]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.9...v0.20.10
[0.20.9]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.8...v0.20.9
[0.20.8]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.7...v0.20.8
[0.20.7]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.6...v0.20.7
[0.20.6]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.5...v0.20.6
[0.20.5]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.4...v0.20.5
[0.20.4]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.3...v0.20.4
[0.20.3]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.2...v0.20.3
[0.20.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.1...v0.20.2
[0.20.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.20.0...v0.20.1
[0.20.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.19.1...v0.20.0
[0.19.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.19.0...v0.19.1
[0.19.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.17.4...v0.18.0
[0.17.4]: https://github.com/victorzhuk/v2ray-rs/compare/v0.17.3...v0.17.4
[0.17.3]: https://github.com/victorzhuk/v2ray-rs/compare/v0.17.2...v0.17.3
[0.17.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.17.1...v0.17.2
[0.17.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.17.0...v0.17.1
[0.17.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.16.1...v0.17.0
[0.16.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.16.0...v0.16.1
[0.16.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.13.1...v0.14.0
[0.13.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.13.0...v0.13.1
[0.13.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.10.2...v0.11.0
[0.10.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.10.1...v0.10.2
[0.10.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.10.0...v0.10.1
[0.10.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.7.4...v0.8.0
[0.7.4]: https://github.com/victorzhuk/v2ray-rs/compare/v0.7.3...v0.7.4
[0.7.3]: https://github.com/victorzhuk/v2ray-rs/compare/v0.7.2...v0.7.3
[0.7.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.6.2...v0.7.0
[0.6.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.5.3...v0.6.0
[0.5.3]: https://github.com/victorzhuk/v2ray-rs/compare/v0.5.2...v0.5.3
[0.5.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.11...v0.4.0
[0.3.11]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.7...v0.3.11
[0.3.7]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.6...v0.3.7
[0.3.6]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.5...v0.3.6
[0.3.5]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.4...v0.3.5
[0.3.4]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/victorzhuk/v2ray-rs/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/victorzhuk/v2ray-rs/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/victorzhuk/v2ray-rs/releases/tag/v0.1.0

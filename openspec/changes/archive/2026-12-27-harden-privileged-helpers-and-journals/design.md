# Design: Privileged Helpers and Journal Hardening

## Context

`crates/antidpi/src/state.rs` already implements the stronger ownership contract (PID-namespace pinning, `ESRCH` confirmation, `geteuid()`, per-euid/per-netns transaction locking with `fstat`, and pinned-dirfd `openat`/`renameat`), while `crates/tun-session/` and `crates/netctl/` still use weaker variants. `crates/run/src/main.rs` drops privileges properly but performs NSS lookup and panicking stderr writes before scrubbing env/FDs/dumpable state.

## Goals / Non-Goals

**Goals:**
- Ensure `v2ray-rs-run` runs no NSS plugin or panicking `std::io` formatting while `euid == 0` with attacker env/FDs.
- Bring `v2ray-rs-tun-session` and `v2ray-rs-netctl` up to the same PID-namespace, liveness, lock, and dirfd-pinned atomic I/O invariants already proven in `crates/antidpi/src/state.rs`.
- Reject `IFF_TAP` and unsafe TUN prefixes in `netctl`, decouple `recover_singbox()` from `xray_down()`, and prevent `ENODEV` or volatile netlink metadata from wedging cleanup.
- Fix QUIC v2 Initial detection and bound UDP/443 NFQUEUE queueing in `antidpi`.

**Non-Goals:**
- Introducing a long-running root daemon or privileged IPC broker.
- Changing user-facing GUI flows or adding new dependencies to `run`/`tun-session`.

## Decisions

### 1. Pre-lookup lockdown in `v2ray-rs-run`
At entry of `main()`, before `resolve_bypass_user()`: call `libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)`, close inherited FDs `>= 3`, read the raw env vars into memory, call `libc::clearenv()`, and repopulate only allowlisted session vars (`TERM`, `LANG`, exact `LC_*`, display/D-Bus vars). After `resolve_bypass_user()` and privilege drop, inject `PATH`, `HOME`, `USER`, and `LOGNAME`. Replace `eprintln!` in `die()` with a loop over `libc::write(2, ...)` (ignoring errors) followed by `libc::_exit(1)`.

### 2. Shared PID-namespace and dirfd-pinned journal safety in `tun-session`
Port the `antidpi/src/state.rs` primitives to `tun-session`:
- Store `pid_namespace_device` and `pid_namespace_inode` in `Ownership` (with `#[serde(default)]` so legacy v1 journals deserialize and fail closed on missing/mismatched PID-ns evidence during automatic cleanup).
- Reject `pid <= 1` and `pid > i32::MAX` in `ProcessIdentity`, and reject `ppid <= 1` in `ProcessIdentity::parent()`.
- Confirm `/proc/<pid>/stat` `NotFound` with `kill(pid, 0) == ESRCH` (returning an error on `EPERM` or unexpected errno, preventing fail-open under `hidepid=2`).
- Use `libc::geteuid()` in `read_with_owner()`.
- Upgrade `write()` to reject empty/relative parent dirs, open parent with `O_DIRECTORY | O_NOFOLLOW`, verify owner-only `0700` `(dev, ino)`, and atomically create (`0600`) + `fsync` + `renameat` through the pinned dirfd.

### 3. `netctl` locking, TAP rejection, ordering, and semantic inventory
- Move `mutation_lock` after CLI argument validation into a per-euid, per-netns lock under a verified `0700` runtime dir (matching `antidpi/state.rs::lock_transaction`), verifying `is_file()`, `uid == euid`, `nlink == 1`, and `mode & 0o077 == 0` on the lock FD.
- Parse `/sys/class/net/<iface>/tun_flags` (hex) and/or netlink `InfoData::Tun` (`IFLA_TUN_TYPE`) to require `IFF_TUN` (`0x0001`) and explicitly reject `IFF_TAP` (`0x0002`).
- In `Owner::reserve()`, verify `InfoKind::Dummy` and empty/matching `IfAlias` before invoking `link().set()`.
- In `Owner::attach()`, persist `device_ifindex` and `Phase::Applying` before marking `IfAlias` (matching `docs/ARCHITECTURE.md`).
- In `Owner::cleanup()`, bind `if let Some(index) = self.verify_device(handle, true).await?` and treat `ENODEV` from `link().del(index)` as `Ok(())`.
- In `verify_inventory()`, compare parsed semantic fields of routes and rules (family, table, prefix, dst/src, oif, metric, kind, protocol, scope, selectors) while ignoring volatile flags (`RTNH_F_LINKDOWN`, `RTA_CACHEINFO`).
- Guard legacy flushers (`del_rules_matching`, `flush_table_rules`, `flush_table_routes`) with `host_has_ipv6()`.
- Decouple `recover_singbox()` from `xray_down()` so `--singbox --force-legacy` flushes table `2022` rules/routes without deleting xray table `2023` or failing on unmarked sing-box TUN links.
- Pass `ifindex` into legacy `net::xray_down()` and verify `is_kernel_tun_link(&link)`.
- Tighten `parse_tun_address()` to reject `/0`, link-local (`169.254.0.0/16`, `fe80::/10`), and IPv4-mapped IPv6 (`::ffff:0:0/96`) addresses.

### 4. `antidpi` QUIC v2, UDP queue cap, and hygiene
- Update `looks_like_quic_initial()` to match `(QUIC_VERSION_V1, 0x00) | (QUIC_VERSION_V2, 0x10)` per RFC 9369 §3.2 and update unit tests (`0xD3` accepted, `0xC3` Retry rejected).
- Add `ct packets 1..=12` (matching TCP) on UDP/443 nftables rules in `nft.rs` so high-throughput QUIC streams stop entering single-threaded NFQUEUE after the initial handshake packets.
- In `main.rs::load_hosts()`, strip one trailing `.` before checking `HOSTLIST_MAX_LINE_BYTES` (253) so `--hosts` matches `--host`.
- In `state.rs`: tighten `owner_pid_valid` to `2..=MAX_OWNER_PID`, require `is_absolute()` on `V2RAYRS_ANTIDPI_STATE`, and unlink via pinned `open_journal_parent()` + `unlinkat`.
- Use `checked_add` for netlink offset arithmetic in `nft.rs` and guard `censor.rs::decode_hex()` with `h.is_ascii()`.

## Risks / Trade-offs

- Adding PID-namespace fields to `tun-session::Ownership` causes pre-upgrade in-flight v1 journals without PID-ns evidence to fail closed and require operator recovery; completed sessions are unaffected.
- Bounding UDP/443 rules with `ct packets 1..=12` prevents NFQUEUE saturation during large QUIC transfers; QUIC Initials occur in the first few packets, and `engine.rs` only inspects outbound Initials plus early `reply_ttl`.
- Rejecting `IFF_TAP` and `/0` TUN addresses tightens helper invariants; valid L3 TUN configs are unaffected.

# Proposal

## Why

The privileged helper binaries (`v2ray-rs-run` setuid-root, `v2ray-rs-netctl` `cap_net_admin`, `v2ray-rs-antidpi` `cap_net_admin,cap_net_raw`) and the shared journal crate (`v2ray-rs-tun-session`) carry concrete security and correctness gaps: `v2ray-rs-run` executes NSS lookup and panicking `eprintln!` while `euid == 0` with unsanitized env/FDs and no `PR_SET_DUMPABLE=0`; `tun-session` lacks PID-namespace pinning, fails open on `/proc/<pid>/stat` `NotFound`, accepts `ppid == 1`, checks `getuid()` instead of `geteuid()`, and writes journals without pinned-dirfd `openat`/`renameat`; `netctl`'s `mutation_lock` is bypassable via alternate journal paths, accepts `IFF_TAP` devices and `/0`/link-local/IPv4-mapped addresses, discards `verify_device()` on cleanup, omits `host_has_ipv6()` in legacy flushers, wedges cleanup on volatile netlink byte differences, and lets `recover_singbox()` run `xray_down()`; and `antidpi` misclassifies QUIC v2 Initial packets (RFC 9369 §3.2) and queues all bidirectional UDP/443 traffic without a conntrack packet limit.

## What Changes

- Harden `crates/run/src/main.rs`: set `PR_SET_DUMPABLE=0`, close inherited FDs `>= 3`, and scrub environment via `libc::clearenv()` + allowlist BEFORE `resolve_bypass_user()`, inject `PATH`/`HOME`/`USER`/`LOGNAME` after lookup, and replace `eprintln!` in `die()` with `libc::write(2, ...)` + `libc::_exit(1)`.
- Reconcile `openspec/specs/tun-process-bypass/spec.md` with actual `v2ray-rs-run` and Arch hook behavior (bare program names resolved strictly against `SAFE_PATH` while rejecting relative paths containing `/`, and `groupadd`/`useradd` rather than `systemd-sysusers`).
- Harden `crates/tun-session/src/lib.rs`: add `/proc/self/ns/pid` `(dev, ino)` pinning to `Ownership`, reject `pid <= 1` / `pid > i32::MAX` and `ppid <= 1`, confirm `/proc/<pid>/stat` `NotFound` via `kill(pid, 0) == ESRCH`, switch `read_with_owner()` to `geteuid()`, and upgrade `write()` to pin a verified `0700` parent directory fd with `openat`/`renameat` (matching `crates/antidpi/src/state.rs`).
- Harden `crates/netctl/src/`: move `mutation_lock` to a per-euid, per-netns lock under a verified `0700` runtime dir with `fstat` checks after CLI validation; require `IFF_TUN` and reject `IFF_TAP`; bind `verify_device()` and ignore `ENODEV` in `Owner::cleanup()`; verify `InfoKind::Dummy` and empty/matching `IfAlias` before `link.set` in `Owner::reserve()`; persist `device_ifindex` + `Phase::Applying` before marking `IfAlias` in `Owner::attach()`; guard legacy IPv6 rule/route flushers with `host_has_ipv6()`; separate `recover_singbox()` from `xray_down()`; reject `/0`, link-local, and IPv4-mapped IPv6 in `parse_tun_address()`; compare parsed semantic fields in `verify_inventory()` ignoring volatile flags (`RTNH_F_LINKDOWN`, `RTA_CACHEINFO`); pass `ifindex` and verify `InfoKind::Tun` in legacy `xray_down()`.
- Fix `crates/antidpi/src/`: fix `looks_like_quic_initial()` for RFC 9369 §3.2 QUIC v2 (`0x10` Initial, rejecting `0x00` Retry); bound UDP/443 nftables rules with `ct packets`; accept valid 253-byte FQDNs with trailing dot in `load_hosts()`; tighten `owner_pid_valid` to `2..=i32::MAX`; require `is_absolute()` on `V2RAYRS_ANTIDPI_STATE`; unlink journals via pinned parent `unlinkat`; use `checked_add` in `nft.rs`; guard `censor.rs` `decode_hex` with `is_ascii()`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `tun-process-bypass`: harden `v2ray-rs-run` pre-lookup environment/FD/dumpable/stderr safety, use `clearenv()`, document bare program lookup against `SAFE_PATH`, and reflect `groupadd`/`useradd` provisioning.
- `tun-mode`: require per-euid/per-netns `netctl` lock with `fstat` checks, reject `IFF_TAP` and unsafe TUN addresses, fix `Owner::cleanup()` `ENODEV` and `Owner::reserve()`/`Owner::attach()` ordering, guard legacy IPv6 flushers, separate `recover_singbox()` from `xray_down()`, compare semantic route/rule identity, and pin `ifindex` + `InfoKind::Tun` on legacy `xray-down`.
- `app-persistence`: add PID-namespace pinning, `ESRCH` liveness verification, `ppid > 1` check, `geteuid()`, and dirfd-pinned atomic writes in `v2ray-rs-tun-session`.
- `antidpi-engine-correctness`: detect QUIC v2 Initial packets per RFC 9369 §3.2, bound UDP/443 NFQUEUE packet counts, tighten `state.rs` owner PID/path/unlink checks, use `checked_add` in netlink parsing, and guard `censor.rs` hex decoding.
- `antidpi-integration`: align `--hosts` 253-byte trailing-dot FQDN validation with `--host`.

## Impact

Scoped to `crates/run/`, `crates/tun-session/`, `crates/netctl/`, and `crates/antidpi/` (no new Cargo dependencies). Eliminates the highest-risk setuid-root, cross-namespace, lock-bypass, and TAP-adoption defects in the privileged layer.

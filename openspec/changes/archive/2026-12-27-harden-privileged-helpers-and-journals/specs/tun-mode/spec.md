## MODIFIED Requirements

### Requirement: Journal identity gates helper commands
Automatic Xray helper operations SHALL require a versioned journal and a separately supplied matching UUID. The helper SHALL validate both and all arguments (rejecting `IFF_TAP`, `/0` prefixes, link-local, loopback, multicast, and IPv4-mapped IPv6 TUN addresses) before locking or opening netlink. It SHALL apply core TUN interface and family rules. A supplied bypass UID SHALL match `v2ray-rs-bypass`. Only an explicit operator override SHALL permit legacy cleanup. The desktop SHALL NOT select it.

#### Scenario: Delayed stop observes a replacement journal
- **WHEN** the session ID does not match the journal or an argument fails validation
- **THEN** the helper SHALL refuse without locking, opening netlink, or changing the journal

#### Scenario: TAP interface or wide prefix refused
- **WHEN** `xray-up` receives an `IFF_TAP` interface (such as `tap0`) or a `/0`, link-local, or IPv4-mapped IPv6 address
- **THEN** the helper SHALL reject the invocation before opening netlink or modifying links

### Requirement: Namespace reservation prevents session collisions
The helper SHALL serialize mutations on a per-effective-UID, per-network-namespace lock under a verified `0700` runtime directory (validating `is_file()`, `uid == euid`, `nlink == 1`, and mode `0600` on the lock FD, never keyed on `--journal`). It SHALL reserve Xray routing state before backend spawn, verifying `InfoKind::Dummy` and empty/matching `IfAlias` before tagging `v2ray-rs-own`. It SHALL reject occupied tables, reserved rule priorities, or interface names. The journal SHALL record the reservation's kernel index and session alias. `attach()` SHALL persist `device_ifindex` and `Phase::Applying` before marking `IfAlias`. Adoption SHALL require live evidence tied to that reservation independently of journal contents. A device that existed before reservation SHALL NOT be adopted. Missing or mismatched evidence SHALL block automatic mutation.

#### Scenario: Concurrent calls with distinct journal paths serialize on shared lock
- **WHEN** two `netctl` invocations supply different `--journal` paths in the same euid and netns
- **THEN** both SHALL contend on the single per-euid, per-netns lock instead of racing on `v2ray-rs-own` or table 2023

#### Scenario: Another profile owns the routing namespace
- **WHEN** another session owns the kernel reservation
- **THEN** setup SHALL fail without changing that session's routes, rules, device, or journal

#### Scenario: Reservation tagging was interrupted
- **WHEN** a reservation exists without the recorded session alias
- **THEN** the helper SHALL refuse automatic mutation

#### Scenario: Journal alone cannot authorize adoption
- **WHEN** the named device predates reservation or the live reservation identity does not match
- **THEN** the helper SHALL refuse adoption and retain recovery evidence

### Requirement: Cleanup verifies exact ownership
Cleanup SHALL verify the reservation, device identity, and parsed semantic route/rule identity (including multiplicity, while ignoring volatile kernel flags such as `RTNH_F_LINKDOWN` and `RTA_CACHEINFO`) before deleting anything. `Owner::cleanup()` SHALL re-verify the live device index and treat `ENODEV` on deletion as already removed. Unknown effects and foreign state SHALL retain recovery state and refuse automatic mutation. Intent SHALL be written before addition and the observed object recorded after acknowledgement.

#### Scenario: Device vanishes during cleanup after xray exits
- **WHEN** the owned TUN device disappears between initial verification and `link().del(index)`
- **THEN** `Owner::cleanup()` SHALL treat `ENODEV` as satisfied and complete reservation cleanup

#### Scenario: Volatile kernel flag does not wedge cleanup
- **WHEN** an owned route gains `RTNH_F_LINKDOWN` or updated `RTA_CACHEINFO` between `finish()` and `cleanup()`
- **THEN** semantic `verify_inventory()` SHALL accept the owned route and complete cleanup

#### Scenario: Foreign state occupies a reserved priority
- **WHEN** foreign or duplicate rule objects appear at a reserved priority
- **THEN** automatic setup or cleanup SHALL refuse before deleting any resource

#### Scenario: Device name or index is reused
- **WHEN** the live device alias or index differs from the recorded identity
- **THEN** automatic teardown SHALL refuse and retain the journal

#### Scenario: Kernel acknowledgement was not recorded
- **WHEN** a mutation intent remains pending and live state contains an unrecorded object
- **THEN** automatic recovery SHALL refuse without treating the object as owned

#### Scenario: Recovery repeats after verified completion
- **WHEN** a completed session is recovered again
- **THEN** the helper SHALL succeed without changing current networking

### Requirement: Legacy helper override requires root
`--force-legacy` SHALL require effective UID zero. Legacy IPv6 rule/route flushers SHALL skip IPv6 dumps when kernel IPv6 is disabled (`!host_has_ipv6()`). Legacy `xray-down --ifindex` SHALL retain its pin and verify `InfoKind::Tun` on the netlink link object. `recover --singbox --force-legacy` SHALL flush table 2022 rules/routes without deleting xray table 2023 state or failing solely because a sing-box device lacks a `v2ray-rs:` alias. A non-root capability holder SHALL be refused before opening netlink or changing kernel or journal state.

#### Scenario: Legacy flush succeeds on ipv6.disable=1 host
- **WHEN** root runs `--force-legacy` `xray-up`, `xray-down`, or `recover` on a host with IPv6 disabled
- **THEN** legacy flushers SHALL skip IPv6 netlink dumps and succeed for IPv4

#### Scenario: Legacy sing-box recovery leaves xray state untouched
- **WHEN** root runs `recover --singbox --iface tun0 --force-legacy`
- **THEN** it SHALL flush table 2022 without deleting xray priorities 8997-9002 or table 2023

#### Scenario: Unprivileged group member rejected on force-legacy
- **WHEN** a non-root `v2ray-rs` group member requests `--force-legacy`
- **THEN** the helper SHALL report a permission error without opening netlink

#### Scenario: Root operator recovery allowed on force-legacy
- **WHEN** a root operator explicitly requests legacy recovery
- **THEN** cleanup SHALL leave resources outside app-owned names and routing state untouched

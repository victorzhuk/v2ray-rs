## MODIFIED Requirements

### Requirement: Startup preflight checks nosuid on canonical backend and helper paths
Preflight and `grant()` SHALL check file capability support on canonical backend, route helper, and anti-DPI helper paths (checking the canonical deepest existing ancestor for `dest_dir`). Helper search SHALL ignore relative directories and verify protected parents. `getcap` fallback SHALL probe `/usr/sbin/getcap`, `/sbin/getcap`, and `/usr/bin/getcap` with executable-file checks when resolving `"getcap"`. Grant staging SHALL create parents under `umask 022`, pass `--` before `id` and `getcap` operands (and use single-token `--journal=` args for route helper calls), verify pinned source device and inode on open against prior inspection, write `$STATE` atomically, retain `$STATE` whenever rollback fails, reconcile `check_prior` after rolling back an interrupted target, and preserve captured stderr/state when `pkexec` closes stdin (`BrokenPipe`) before payload streaming completes. Mount parsing SHALL decode octal escapes as raw bytes before UTF-8 conversion and skip malformed rows. Enrollment verification (`account_enrolled`) SHALL use `getgrouplist` matching `tun::account_membership`. ACL probes SHALL NOT deadlock on stderr.

#### Scenario: BrokenPipe on relocating grant preserves polkit stderr
- **WHEN** a user cancels polkit or a pre-copy check rejects a multi-megabyte relocating grant
- **THEN** `stream_payloads` SHALL collect stdout/stderr and exit status instead of hiding the refusal behind a `Broken pipe` probe error

#### Scenario: Interrupted relocating grant recovers on first retry
- **WHEN** a prior relocating grant died after replacing a destination binary and the user retries Grant
- **THEN** `recover_interrupted` and `check_prior` SHALL reconcile against the pre-interruption state so the first retry succeeds

#### Scenario: Non-ASCII mount path with space keeps nosuid/noexec/ro flags
- **WHEN** `/proc/self/mounts` lists a mount such as `/mnt/Диск\0401` with `nosuid` or `ro`
- **THEN** `unescape_mount` SHALL preserve UTF-8 bytes so mount checks enforce `nosuid`/`noexec`/`ro`

#### Scenario: Debian minimal PATH finds /usr/sbin/getcap
- **WHEN** `PATH` omits `/usr/sbin` and `/sbin` on a host with `/usr/sbin/getcap` installed
- **THEN** `resolve_getcap_program` SHALL locate `/usr/sbin/getcap`

#### Scenario: Symlinked backend pointing onto a nosuid mount is caught at preflight
- **WHEN** a backend path resolves through a symlink to a `nosuid` mount
- **THEN** both `grant()` and preflight SHALL refuse before elevation or spawn and report the reason

#### Scenario: Helper on a nosuid mount fails preflight cleanly
- **WHEN** the canonical route helper or anti-DPI helper is on a `nosuid` mount
- **THEN** preflight SHALL refuse before spawn and report the reason

#### Scenario: Helper has unprotected parents
- **WHEN** a privileged helper has unprotected parent directories
- **THEN** preflight SHALL refuse before spawn and report the reason

#### Scenario: Relative helper entry or replaced grant source
- **WHEN** helper lookup encounters a relative search directory or grant staging observes an identity change on open
- **THEN** lookup SHALL ignore the relative directory and staging SHALL reject the replaced source

#### Scenario: Blank line in mount table does not abort parsing
- **WHEN** blank or short rows precede the target mount entry
- **THEN** mount inspection SHALL still find the target entry

### Requirement: Proxy hostname resolution is bootstrapped
For TUN connections only, the system SHALL resolve hostname-addressed proxy nodes (comparing normalized ASCII-lowercase domains without trailing dots) through the OS resolver on isolated threads off Tokio's blocking pool before tunnel routes block unmarked lookups, carrying both address families into static host overrides while connections without TUN never pin node hostnames. When no fail-closed TUN routing state is installed (`sing-box` TUN or non-strict `xray` TUN), hostnames SHALL be resolved lazily per candidate; before strict `xray` TUN installs routes, pre-pinning SHALL be bounded to at most 8 planned candidates (and their `via_node`s). When dead fail-closed routes from `Error` remain installed, reconnect SHALL skip live OS lookups and TCP pin probes in favor of `last_good_pins`, and `Stop` SHALL cancel in-flight lookups and probes immediately. Kernel DNS capture SHALL be armed only when every hostname-addressed node of the candidate has a usable override, notifying and logging once per attempt when capture stays off, with the TUN runtime built from the same effective settings as the config.

#### Scenario: Hostname node is pinned before the tunnel exists
- **WHEN** a connection starts with TUN enabled and the selected node is addressed by a hostname
- **THEN** the system SHALL resolve it through the operating-system resolver before the route helper runs, and the generated config SHALL contain a host override for that hostname

#### Scenario: Mixed-case hostname matches lowercase pin or host override
- **WHEN** a proxy node uses `Node.Example.COM` and `dns.hosts` or `last_good_pins` holds `node.example.com`
- **THEN** pinning and DNS-capture checks SHALL match them without duplicating entries or disabling capture

#### Scenario: No pinning without TUN
- **WHEN** a connection starts with TUN disabled and the selected node is addressed by a hostname
- **THEN** the system SHALL NOT resolve it in advance and the generated config SHALL contain no host override for it that the user did not configure

#### Scenario: Lazy per-candidate resolution when no routes stay parked
- **WHEN** a `sing-box` TUN or non-strict `xray` TUN connection starts across 50 hostname-addressed subscription nodes and candidate 1 succeeds
- **THEN** only candidate 1 (and any `via_node` it uses) SHALL be resolved through the OS resolver, without disclosing the remaining 49 hostnames

#### Scenario: Failover does not resolve through a parked tunnel
- **WHEN** a strict `xray` TUN candidate fails, its routing state stays installed, and failover advances within the bounded lookahead (`<= 8` candidates)
- **THEN** the next candidate's hostname SHALL already have been resolved before the first candidate installed routes, and no live OS lookup SHALL run while strict routing state is installed

#### Scenario: Reconnect under parked strict routes uses last good pins immediately
- **WHEN** strict `xray` TUN is parked in `Error` with dead fail-closed routes installed and an automatic reconnect starts
- **THEN** the reconnect SHALL skip live `os_lookup` and `probe_pins` timeouts and immediately use `last_good_pins`

#### Scenario: Stop cancels in-flight hostname lookup or pin probe
- **WHEN** the user invokes Disconnect while `os_lookup` or `probe_pins` is awaiting network I/O
- **THEN** the lookup or probe SHALL abort immediately and the session SHALL transition to `Stopped` without waiting for resolver or TCP probe timeouts

#### Scenario: Unreachable pinned addresses are dropped
- **WHEN** a hostname resolves to three addresses and only one accepts a TCP connection on the node's port
- **THEN** the generated config SHALL pin only that address

#### Scenario: No address answers
- **WHEN** none of a hostname's resolved addresses accepts a TCP connection on the node's port
- **THEN** the generated config SHALL pin all resolved addresses

#### Scenario: Last good addresses cover a failed lookup
- **WHEN** a session pinned `proxy.example.com` and reached `Running`, and a later automatic reconnect cannot resolve that hostname
- **THEN** the reconnect SHALL pin the addresses the earlier session used

#### Scenario: Unusable answers do not count as resolved
- **WHEN** a hostname resolves only to addresses of a family xray's query strategy will not use
- **THEN** the node SHALL count as unpinned and DNS capture SHALL stay off

#### Scenario: Capture stays off when the config carries no override
- **WHEN** any hostname-addressed node has no host override in the generated config
- **THEN** the route helper SHALL be invoked without DNS capture, and the session SHALL still start

#### Scenario: Disabled capture is visible
- **WHEN** xray TUN with DNS hijack enabled starts a candidate whose hostname could not be pinned
- **THEN** the user SHALL see a notification that DNS capture is off for the session, the process log SHALL contain a notice naming the hostname, and the session record SHALL state that DNS capture is off

#### Scenario: Route helper and config agree
- **WHEN** a runtime profile overrides TUN settings for the connection
- **THEN** the route helper SHALL be configured from the same effective settings used to generate the config

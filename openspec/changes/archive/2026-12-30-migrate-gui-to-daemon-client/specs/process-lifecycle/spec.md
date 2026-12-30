## MODIFIED Requirements

### Requirement: Cleanup on app exit
`v2ray-rsd` SHALL terminate the backend on daemon exit using `runtime_dir/backend.pid`, escalating from SIGTERM to SIGKILL if needed. It SHALL run automatic journaled recovery for verified xray TUN sessions and retain unverified sing-box or legacy markers for operator recovery. Exiting `v2ray-rs` GUI SHALL detach without stopping the daemon or backend.

#### Scenario: Normal app exit
- **WHEN** `v2ray-rsd` exits via `SIGTERM` or `daemon stop` while a backend is running
- **THEN** `v2ray-rsd` SHALL send SIGTERM to the backend process and wait for verified exit and route teardown before completing shutdown

#### Scenario: Normal GUI exit leaves daemon and backend running
- **WHEN** the user quits the `v2ray-rs` GUI while connected
- **THEN** the GUI SHALL close its IPC connection and exit without sending SIGTERM to the backend process

#### Scenario: PID file for crash recovery
- **WHEN** `v2ray-rsd` starts and finds a PID file from a previous run at `runtime_dir/backend.pid`
- **THEN** `v2ray-rsd` SHALL verify the recorded backend identity and signal only the pinned matching process, escalating from SIGTERM to SIGKILL if it does not exit within the timeout

#### Scenario: PID file does not leak across profiles
- **WHEN** `v2ray-rsd` launches with one profile while a backend from a different profile is running
- **THEN** it SHALL only inspect the PID file under the active profile's `runtime_dir` and SHALL NOT touch other profiles' processes

#### Scenario: TUN route recovery after unclean shutdown
- **WHEN** `v2ray-rsd` starts and the versioned journal shows a dead prior xray TUN session with verified ownership
- **THEN** `v2ray-rsd` SHALL run automatic journaled recovery for xray, while refusing automatic destructive cleanup for unverified sing-box or legacy markers

### Requirement: Single-instance lock per profile
`v2ray-rsd` SHALL hold an exclusive advisory lock on `runtime_dir/v2ray-rs.lock` (owned `0700` dir, regular `0600` non-symlink file, atomic PID sidecar) through daemon shutdown. `v2ray-rs` GUI SHALL use a separate `runtime_dir/v2ray-rs-ui.lock` and session D-Bus activation so GUI launches never contend with `v2ray-rsd`'s runtime lock.

#### Scenario: GUI launch coexists with running daemon lock
- **WHEN** `v2ray-rsd` already holds `runtime_dir/v2ray-rs.lock` and the user launches `v2ray-rs` GUI
- **THEN** `v2ray-rs` SHALL connect to `v2ray-rsd` without contending on `v2ray-rs.lock`

#### Scenario: Second instance on default paths focuses primary window
- **WHEN** a second ordinary graphical launch targets the same default profile while the first GUI window is open
- **THEN** it SHALL activate the primary window, leave the stamp untouched, and exit with code `0`

#### Scenario: Second instance of the same profile is refused
- **WHEN** the daemon runtime lock or GUI lock is held, activation is unavailable or bypassed, and the holder PID is readable
- **THEN** the caller SHALL exit with code `75`, report the holder PID, and leave the stamp unchanged

#### Scenario: Lock contention without readable stamp does not report caller PID
- **WHEN** activation cannot proceed and the contended lock has no readable holder PID or stamp
- **THEN** the caller SHALL exit with code `75` and report an unknown holder, not its own PID
- **AND** it SHALL leave the stamp unchanged

#### Scenario: Unsafe runtime directory or lock
- **WHEN** the runtime directory fails ownership or mode checks, or the lock is a symlink or unsafe file
- **THEN** acquisition SHALL fail without replacing the lock or PID sidecar

#### Scenario: Different profiles run side-by-side
- **WHEN** profiles use distinct runtime directories
- **THEN** their daemons and GUIs SHALL lock independently

#### Scenario: Lock is released on shutdown
- **WHEN** `v2ray-rsd` or `v2ray-rs` stops or exits
- **THEN** its respective lock SHALL become available to the next launch, but not before

### Requirement: Termination signals and panics leave a record
`v2ray-rsd` SHALL handle SIGTERM, SIGINT, and SIGHUP by gracefully stopping any running backend (`app-quit` log record) and releasing TUN state before exiting. `v2ray-rs` GUI SHALL handle those signals by flushing client edits and detaching without stopping `v2ray-rsd`. Panics in either binary SHALL log message and location before continuing.

#### Scenario: SIGTERM while connected
- **WHEN** `v2ray-rsd` receives SIGTERM while a backend is running
- **THEN** the daemon log SHALL record the signal, the backend SHALL be stopped gracefully, and `backend.log` SHALL contain an exit record with reason `app-quit`

#### Scenario: SIGTERM to GUI while connected
- **WHEN** `v2ray-rs` GUI receives SIGTERM while a backend is running under `v2ray-rsd`
- **THEN** the GUI SHALL detach cleanly without stopping the backend or tearing down TUN routes

#### Scenario: Panic is logged
- **WHEN** code on any thread in `v2ray-rsd` or `v2ray-rs` panics
- **THEN** the process log file SHALL contain an `error` record with the panic message and source location

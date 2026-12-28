## MODIFIED Requirements

### Requirement: Restart backend process
The system SHALL support restarting the backend process (stop then start) on explicit user request (`Apply & Restart`). Configuration edits while a session is running SHALL preserve the active launch config and raise the restart-required banner rather than restarting automatically.

#### Scenario: Config-triggered restart
- **WHEN** the user edits configuration while connected and activates Apply & Restart
- **THEN** the system SHALL drain edits, stop the current process, and start a new one with the updated config (never auto-restarting without explicit Apply & Restart)

#### Scenario: Manual restart
- **WHEN** the user requests a restart
- **THEN** the system SHALL perform a graceful stop followed by a start

### Requirement: Cleanup on app exit
The system SHALL ensure the backend process is terminated when the application exits, using a profile-scoped PID file. When an orphaned process does not exit after SIGTERM, the system SHALL escalate to SIGKILL. When the prior run used xray TUN mode with verified ownership evidence, the system SHALL run automatic journaled recovery; for sing-box or unverified/legacy state, the system SHALL retain the journal and require explicit operator recovery rather than flushing routes automatically.

#### Scenario: Normal app exit
- **WHEN** the user quits the application
- **THEN** the system SHALL send SIGTERM to the backend process and wait for it to exit before completing shutdown

#### Scenario: PID file for crash recovery
- **WHEN** the app starts and finds a PID file from a previous run at `runtime_dir/backend.pid`
- **THEN** the system SHALL check if that process is still running and kill it if so, escalating from SIGTERM to SIGKILL if it does not exit within the timeout

#### Scenario: PID file does not leak across profiles
- **WHEN** the app launches with one profile while a backend from a different profile is running
- **THEN** the system SHALL only inspect the PID file under the active profile's `runtime_dir` and SHALL NOT touch other profiles' processes

#### Scenario: TUN route recovery after unclean shutdown
- **WHEN** the app starts and the versioned journal shows a dead prior xray TUN session with verified ownership
- **THEN** the system SHALL run automatic journaled recovery for xray, while refusing automatic destructive cleanup for unverified sing-box or legacy markers

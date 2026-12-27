## MODIFIED Requirements

### Requirement: Log files are bounded and private
Each log SHALL rotate at 5 MiB and keep at most three archived files. App-owned active and archived logs SHALL be opened with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, verified as owner-owned regular files, and set to mode `0600`. The log directory SHALL have mode `0700`. `LogBuffer::with_capacity(0)` SHALL retain zero lines. Application logs SHALL NOT contain subscription URLs or node credentials.

#### Scenario: Rotation
- **WHEN** the next write reaches the rotation limit
- **THEN** the writer SHALL advance the archive sequence, retain at most three archives, and continue in a new file

#### Scenario: Active log symlink or FIFO refused
- **WHEN** the active log file path is a symlink or FIFO
- **THEN** `RotatingFileWriter::open_file` SHALL refuse to open or `chmod` the target

#### Scenario: Permissions
- **WHEN** the app opens an existing app-owned regular log
- **THEN** it SHALL set mode `0600` before appending

#### Scenario: Zero-capacity LogBuffer retains nothing
- **WHEN** a `LogBuffer` is constructed with capacity `0` and lines are pushed
- **THEN** the buffer SHALL remain empty

#### Scenario: No credentials in application records
- **WHEN** an update or connection attempt is logged
- **THEN** the record SHALL identify it by name without its URL, UUID, or password

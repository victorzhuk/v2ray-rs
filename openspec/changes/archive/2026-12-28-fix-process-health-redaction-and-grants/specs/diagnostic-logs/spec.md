## MODIFIED Requirements

### Requirement: Backend lines are written without terminal escapes
The system SHALL remove ANSI escapes and replace embedded CR and LF before storing backend or route-helper output in the file or in-memory tail. It SHALL cap each record at 16 KiB without splitting multi-byte UTF-8 sequences or leaking credentials split across 16 KiB chunk boundaries (`StreamRedactor` SHALL sanitize the combined buffer before retaining a redacted tail on a floor UTF-8 boundary). It SHALL preserve backend timestamps and include the local UTC offset in each session record.

#### Scenario: Credential crossing chunk boundary stays masked
- **WHEN** a backend writes a line longer than 16 KiB with a secret straddling `16384 - hold` or byte `16384`
- **THEN** neither fragment of the secret SHALL appear unmasked in `LogBuffer`, UI logs, `backend.log`, or exit summaries

#### Scenario: Multi-byte UTF-8 at 16 KiB boundary stays intact
- **WHEN** `read_bounded_line` reaches `max_bytes` inside a multi-byte UTF-8 sequence
- **THEN** it SHALL back up to the preceding char boundary instead of emitting replacement characters

#### Scenario: sing-box color codes
- **WHEN** a backend record contains terminal escapes, embedded line breaks, or oversized content
- **THEN** the file and view SHALL contain bounded single-line records without escape bytes

#### Scenario: UTC offset recorded
- **WHEN** a session starts on a host at UTC+03:00
- **THEN** the session record SHALL contain `utc_offset=+03:00`

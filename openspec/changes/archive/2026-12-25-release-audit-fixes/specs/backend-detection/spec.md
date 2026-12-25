## MODIFIED Requirements

### Requirement: Version probes drain pipes concurrently and skip redundant onboarding scans
Backend version and capability probes SHALL drain stdout and stderr concurrently under byte caps while observing process exit. The five-second version-probe deadline SHALL include process completion and pipe draining. A descendant holding a pipe open SHALL NOT extend the deadline. Completed onboarding SHALL skip the wizard's initial `detect_all()` scan.

#### Scenario: Verbose backend output completes within probe timeout
- **WHEN** a backend writes more than 64 KiB across both streams before exiting
- **THEN** the probe SHALL collect bounded output without deadlocking

#### Scenario: A wrapper leaves a pipe open
- **WHEN** a version wrapper exits but a descendant keeps either pipe open
- **THEN** the version probe SHALL finish or report timeout within its five-second deadline

#### Scenario: Completed onboarding skips startup wizard backend scan
- **WHEN** the application starts with `onboarding_complete = true`
- **THEN** the wizard SHALL NOT run its initial backend scan

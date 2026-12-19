## MODIFIED Requirements

### Requirement: Comparable evidence for a renderer change
A decision to adopt a renderer SHALL include matched baseline and candidate measurements of launch, input latency under load, memory and idle CPU, including the tray-only state. The record SHALL identify the workload, repetitions, predeclared budgets, measured benefit and any regressions.

#### Scenario: Smooth demo lacks a baseline
- **WHEN** baseline results, a required desktop run or acceptance budgets are missing
- **THEN** the candidate SHALL remain on hold and the release default SHALL stay unchanged

#### Scenario: A measured improvement breaks a mandatory workflow
- **WHEN** scrolling improves but keyboard access, screen reader actions, tray recovery or clean exit fails
- **THEN** the candidate SHALL NOT qualify until that failure is fixed and retested

#### Scenario: The latency clock starts after injection
- **WHEN** input latency is scored
- **THEN** the clock SHALL start before the injector delivers the input, the injector duration SHALL be recorded per action, and each scored action SHALL be one input event

#### Scenario: The workload feed is not running for the whole window
- **WHEN** a run starts before the workload feed advances or the feed falls below the declared rate on either build
- **THEN** the run SHALL be unmeasured and SHALL NOT count toward the repetition budget

#### Scenario: The record names the tested artifact
- **WHEN** a matrix certifies a candidate
- **THEN** the record SHALL carry the revision, the candidate SHA-256, every gate status and the CI run that built the candidate

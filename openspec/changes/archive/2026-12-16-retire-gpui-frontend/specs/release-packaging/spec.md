> Withdrawn in `a136c81`. The project retained GTK source builds.

## ADDED Requirements

### Requirement: Frontend retirement follows a successful release

The project SHALL retain the GTK build option until the first published GPUI release reaches the next release candidate review with passing package and rollback checks and no unresolved blocking regressions. On success it SHALL retire the GTK implementation and temporary renderer selectors while preserving versioned rollback artifacts.

#### Scenario: A blocking regression remains

- **WHEN** the review identifies a launch, accessibility, data integrity, session cleanup or packaging failure that blocks a supported workflow
- **THEN** retirement SHALL stop and the documented rollback path SHALL remain available

#### Scenario: Retirement completes

- **WHEN** the observation period passes and the temporary options are removed
- **THEN** the default and all-features builds SHALL pass the same release checks without GTK build tools or a frontend selection flag

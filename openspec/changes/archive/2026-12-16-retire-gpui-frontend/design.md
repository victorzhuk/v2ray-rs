> Withdrawn in `a136c81`. The project retained GTK source builds.

# Design

## Context

The first published GPUI release retains the GTK implementation and temporary frontend selectors for the observation window and rollback. Retirement removes that fallback only after the release passes the required checks.

## Goals / Non-Goals

Retire the GTK implementation and temporary renderer selectors without losing versioned rollback artifacts or historical installer handling. Exclude new distribution channels, protocol changes, schema changes and profile resets.

## Decisions

### Entry condition

Start this change only after the first published GPUI release reaches the next release candidate review with passing package and rollback checks and no unresolved blocking regressions.

### Ordered retirement steps

1. Review the first published GPUI release and record the blocking issue count.
2. Repeat the package and rollback checks. If a blocking issue remains, defer retirement and exercise the rollback runbook.
3. Remove the GTK views, Relm4, the GResource build step and both frontend flags.
4. Refresh the lockfile and remove obsolete GTK CI paths and documentation.
5. Verify default and all-features builds without GTK tooling.
6. Repeat the package matrix.
7. Retest the historical installer path for `V2RAY_RS_VERSION<=0.22.1`.

## Risks / Trade-offs

- Removing GTK before the observation window closes loses the tested rollback source. Keep the entry condition blocking.
- Historical installers must continue to select and validate GTK releases after the source tree no longer builds GTK.

## Migration Plan

Keep versioned GTK artifacts available for rollback throughout retirement. Complete the ordered steps before shipping the unconditional GPUI build.

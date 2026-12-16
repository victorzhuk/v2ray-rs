# Proposal

**Closed as superseded on 2026-12-16.** Commit `a136c81` replaced this proposal with `retain-gtk-linux-source-build`.
GTK remains available for source builds. The original retirement requirement below never took effect.

## Why

The temporary frontend selectors and GTK implementation remain after the first GPUI release only to preserve the rollback path and observation window. They add build dependencies, CI paths and maintenance cost once the release passes its package and rollback checks.

## What Changes

- Retire the GTK implementation and temporary frontend features after the first published GPUI release passes the package and rollback checks at the next release candidate review.
- Preserve versioned GTK rollback artifacts and historical installer handling after retirement.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-packaging` gains the frontend retirement requirement.

## Impact

This affects `crates/ui`, workspace dependencies, Makefile, CI and release workflows, staging, installers, Arch recipes, Debian metadata, and installation and contributor docs. Session protocols, privileged operations and storage schemas stay unchanged.

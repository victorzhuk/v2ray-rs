# Proposal

## Why

Passing the GPUI workflow tests still leaves a distribution risk. The tarball installer checks GTK versions, the AppImage bundles GTK, and the current smoke test can pass with a blank window.

## What Changes

- Start stage 5 of 5 only after `port-gpui-workflows` passes. Build unpublished GPUI packages, repeat Linux qualification on the full application and rehearse a downgrade to the last verified GTK release.
- **BREAKING** Replace the GTK runtime requirements with measured GPUI requirements for new releases. Retain the installed command, desktop identity, profile formats, helper boundaries and existing Linux compatibility targets.
- Switch Cargo defaults and all release channels together after the rehearsal. Require the exact release artifacts to pass display, shutdown and installer checks before publication.
- Retire the temporary frontend features and GTK implementation in the separate `retire-gpui-frontend` change after the first published GPUI release passes the package and rollback checks. Keep versioned GTK artifacts available for rollback.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-packaging` gains Linux runtime, artifact qualification and rollback requirements. Frontend retirement moves to `retire-gpui-frontend`.

## Impact

This affects `crates/ui`, workspace dependencies, Makefile, CI and release workflows, staging, installers, Arch recipes, Debian metadata, and installation and contributor docs. Session protocols, privileged operations and storage schemas stay unchanged.

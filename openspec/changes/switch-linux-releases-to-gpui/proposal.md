# Proposal

## Why

The source tree already selects GPUI. Package smoke tests passed on earlier revisions, but full application qualification failed.
Publishing a tag without checking that verdict could promote an unqualified build.

## What Changes

- The workflow port is archived. Build unpublished GPUI packages, repeat Linux qualification on the full application and rehearse a downgrade to the last verified GTK release.
- **BREAKING** Replace the GTK runtime requirements with measured GPUI requirements for new releases. Retain the installed command, desktop identity, profile formats, helper boundaries and existing Linux compatibility targets.
- Keep candidate builds unpublished until qualification and rehearsal pass. Require the exact release artifacts to pass display, shutdown and installer checks before publication.
- Keep GTK available through Cargo features across releases. Preserve versioned GTK artifacts for rollback.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-packaging` gains Linux runtime, artifact qualification and rollback requirements. `retain-gtk-linux-source-build` covers ongoing GTK source support.

## Impact

This affects `crates/ui`, workspace dependencies, Makefile, CI and release workflows, staging, installers, Arch recipes, Debian metadata, and installation and contributor docs. Session protocols, privileged operations and storage schemas stay unchanged.

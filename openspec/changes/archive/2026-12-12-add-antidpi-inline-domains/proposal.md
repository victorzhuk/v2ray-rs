# Proposal

## Why

Anti-DPI domain filtering currently requires a separate text file even to add one domain. Users should be able to add a domain in Preferences without abandoning or editing their existing hostlist file.

## What Changes

- Add and remove individual domains in Anti-DPI Preferences. Persist those domains separately from the optional hostlist path.
- Match domains from either source when both are configured. Keep existing matching, traffic coverage, and next-connect behavior.
- Preserve file-only settings and report an unreadable configured file even when inline domains exist.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `antidpi-preferences-ui`: Edit individual domains alongside the existing hostlist file field.
- `antidpi-integration`: Pass both sources to the helper and use their union for filtering.

## Impact

Affected areas: saved Anti-DPI settings, preferences, the connection snapshot and helper invocations, helper input validation, and operator documentation. No new dependency or change to packet strategies, firewall rules, or privileges.

# Spec Delta

## Purpose

Adds explicit subscription refresh, proxy URI import, committed add identities, journal-targeted recovery, and session health to the daemon IPC contract.

## ADDED Requirements

### Requirement: Explicit subscription refresh
The daemon SHALL accept `subscription_refresh` with one subscription ID. It SHALL reconcile the current source and return the committed revision and the node, added, removed, and unchanged counts.

#### Scenario: Explicit refresh commits one revision
- **WHEN** a client requests refresh of a known subscription whose source can be read
- **THEN** the daemon SHALL commit the reconciled subscription in one revision and return the committed counts
- **AND** it SHALL NOT replace a source that changed during the fetch

### Requirement: Manual node import by proxy URI
The daemon SHALL accept `manual_node_import` with a proxy URI and an optional remark. It SHALL validate the parsed node before storing it.

#### Scenario: Invalid URI is rejected without mutation
- **WHEN** a client submits an invalid proxy URI
- **THEN** the daemon SHALL return `validation_failed` without echoing the URI or changing the workspace

### Requirement: Add replies identify the committed item
The `subscription_add` and `manual_node_import` replies SHALL include the committed `revision` and item `id`. Clients SHALL use that `id` to identify the added item.

#### Scenario: Another client adds an item concurrently
- **WHEN** another mutation adds a different item before the caller reads the resulting workspace
- **THEN** the caller SHALL still identify its own added item

### Requirement: Recover the daemon's authoritative target
The daemon SHALL accept `recover_pending` with the expected recovery kind and the operator release decision. It SHALL check authorization, verify that the pending kind still matches, and resolve the target under the mutation lock. TUN recovery SHALL require explicit operator release and use the journal target, or the validated configured fallback when no authoritative journal target exists.

#### Scenario: TUN settings changed after journal creation
- **WHEN** an authorized client confirms TUN release and the configured target differs from the journal
- **THEN** the daemon SHALL validate and use the journal target rather than the configured target

#### Scenario: Recovery state changed before release
- **WHEN** the current pending kind differs from the requested expected kind
- **THEN** the daemon SHALL reject recovery without running a helper

### Requirement: Session health in daemon status
The `daemon_status` response SHALL expose optional session health with a boolean verdict and optional detail. Clients SHALL accept responses without the health field.

#### Scenario: Health verdict is available in status
- **WHEN** the current session reports a health verdict
- **THEN** `daemon_status` SHALL report that verdict and its detail for the same session

### Requirement: Client reports authorization on early hello closure
The shared daemon client SHALL classify a peer close before the hello response as an authorization failure naming the target socket.

#### Scenario: Unauthorized peer is closed before hello
- **WHEN** the daemon closes an unauthorized peer before sending a hello response
- **THEN** the client SHALL report the failure without trying another socket

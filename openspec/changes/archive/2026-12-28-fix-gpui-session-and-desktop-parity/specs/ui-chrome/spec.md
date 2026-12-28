## MODIFIED Requirements

### Requirement: Restart-required banner
While the backend is starting or running, the main window SHALL show a persistent banner when `RuntimeConfigSnapshot::diverges_from` reports divergence from committed settings. The banner SHALL offer Apply & Restart and Discard. Discard SHALL restore affected runtime settings through the shared writer and synchronize window lifecycle settings such as `minimize_to_tray`. It SHALL dismiss the banner only after restoration commits. A successful restart or completed disconnect SHALL also resolve the banner.

#### Scenario: Connected DNS or routing change
- **WHEN** a committed DNS or routing edit differs from the launched snapshot
- **THEN** the app SHALL display Apply & Restart and Discard

#### Scenario: Minimize-to-tray follows rollback, reset, and discard
- **WHEN** a `minimize_to_tray` edit fails to save, resets to defaults, or is discarded
- **THEN** GPUI `lifecycle.minimize_to_tray` SHALL match the committed `desktop.settings.minimize_to_tray` value

#### Scenario: Discard cannot save the restoration
- **WHEN** the writer rejects restoration
- **THEN** the app SHALL report the failure and retain the banner

#### Scenario: Divergence resolved
- **WHEN** restoration commits, restart applies the requested changes, or disconnect completes
- **THEN** the app SHALL dismiss the banner

## ADDED Requirements

### Requirement: Config preview resolves effective imported profiles and DNS subnet hint matches validation
`ConfigPreview` in both frontends SHALL resolve the active subscription's `imported_profile` via `resolve_effective_config` before generating preview JSON. DNS Client Subnet hints SHALL specify IP-only syntax (matching `IpAddr` validation), and enabling DNS or changing DNS strategy in GPUI SHALL validate the current DNS state before saving.

#### Scenario: Preview uses imported profile rules and DNS
- **WHEN** the first candidate belongs to a subscription with `use_imported_profile = true`
- **THEN** GPUI Config Preview SHALL reflect the imported routing and DNS profile instead of global settings alone

#### Scenario: DNS Client Subnet placeholder instructs IP address
- **WHEN** the user views DNS Client Subnet in GPUI Preferences
- **THEN** the placeholder and description SHALL describe an IP address (not CIDR) matching runtime validation

#### Scenario: GTK routing hides disabled-subscription detours and preserves run order
- **WHEN** GTK renders routing preferences with interleaved groups and a disabled subscription
- **THEN** it SHALL display contiguous `routing_rules.runs()` and exclude nodes from disabled subscriptions in `via_node` choices

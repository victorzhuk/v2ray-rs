## MODIFIED Requirements

### Requirement: TUN configuration page
The system SHALL present a TUN configuration page in the preferences dialog with
an enable toggle, interface name, MTU, IPv4 address, and optional IPv6 address
fields in both GPUI and GTK, plus an advanced section. Field input SHALL be
validated and SHALL NOT persist invalid values. The advanced section SHALL
expose three exclusion lists — excluded routes (CIDR), excluded domains
(suffix), and excluded applications (process name) — each gated to the backends
that support it.

#### Scenario: Primary TUN fields
- **WHEN** the user opens the TUN page with a TUN-capable backend selected
- **THEN** the page SHALL show an enable switch, an interface-name entry, an MTU spin control, an IPv4 address (CIDR) entry, and an optional IPv6 address (CIDR) entry, and invalid entries SHALL be rejected with an error indication without being saved

#### Scenario: Advanced TUN fields
- **WHEN** the user expands the advanced section
- **THEN** the page SHALL expose stack, strict route, DNS hijack mode, an excluded-routes (CIDR) list, an excluded-domains list, and an excluded-applications list, validating CIDR and domain entries before saving, with the excluded-routes and excluded-domains lists applying to both backends and the excluded-applications list applying to sing-box only, marking rows that do not apply to the active backend as insensitive with a note

### Requirement: Capability and backend gating in the UI
The TUN page SHALL reflect backend support and capability state using shared `HelperAccess` and relocation classification in both GPUI and GTK and SHALL offer the privilege grant inline, including first-time relocating grants when helpers have not yet been installed under `/usr/local/lib/v2ray-rs`.

#### Scenario: Grant action when capabilities are missing
- **WHEN** TUN is enabled but the backend binary lacks `CAP_NET_ADMIN`
- **THEN** the page SHALL show a "Grant TUN privileges" button that triggers the one-time `pkexec` grant and refreshes the displayed capability state when it completes

#### Scenario: First-time relocating grant runs from GPUI
- **WHEN** GPUI runs from a `nosuid` mount and `/usr/local/lib/v2ray-rs/v2ray-rs-netctl` does not yet exist
- **THEN** invoking Grant SHALL pass the resolved helper and anti-DPI candidate paths to `v2ray_rs_process::grant()` instead of aborting on missing destination files

#### Scenario: TUN unavailable for v2ray
- **WHEN** the active backend is v2ray
- **THEN** the enable toggle SHALL be insensitive with a note that TUN requires sing-box or xray

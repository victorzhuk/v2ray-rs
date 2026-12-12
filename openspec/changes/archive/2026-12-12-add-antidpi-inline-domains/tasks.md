# Tasks

## 1. Settings and helper

- [x] 1.1 Add the default-empty inline domain list and shared validation. Verify old settings load unchanged, valid edits round-trip, and invalid or duplicate input is rejected without broadening the filter.
- [x] 1.2 Pass the snapshot's domains to both helper invocations. Merge inline and file inputs in the helper. Verify both sources, either source alone, neither source, a configured empty file, and rejection before firewall setup for invalid inline input or an unreadable file. Update the operator reference for the arguments and process visibility.

## 2. Preferences

- [x] 2.1 Add accessible single-domain Add and per-entry Remove controls. Verify persistence after reopening the app, error feedback without mutation, and preservation of the configured hostlist path and file. Update setup instructions for inline domains and the TOML list.

## 3. Integration acceptance

- [x] 3.1 Use a disposable desktop profile to verify that an inline edit while connected shows the restart banner and that Apply & Restart uses the new snapshot without changing the hostlist file.
- [x] 3.2 Exercise the existing disposable network-namespace traffic harness. Verify matching traffic from each domain source, an unrelated name, and unchanged QUIC under a configured filter. Record evidence from the exercised traffic paths, with a positive control for packet processing. A skipped privileged scenario does not pass.

## Acceptance evidence

The GTK tests used a disposable desktop profile, a stub backend and a recording helper.
Both helper commands received the edited list only after Apply & Restart.
The hostlist path and bytes survived the restart and a fresh app launch.
Removing the last inline name without a file cleared both filter arguments.

Both traffic tests ran with `V2RAY_RS_REQUIRE_NETNS=1` in disposable namespaces.
The unfiltered control recorded 8 outbound and 12 inbound TCP packets, zero
unparseable packets and one QUIC burst. With filtering enabled, all three
TLS handshakes completed. The helper processed `www.example.com` from the
file and `www.example.org` from the inline list. It passed `notexample.com`
through unchanged. The receiver got exactly one byte-identical QUIC datagram,
and the queue trace showed no QUIC burst.

Both helper commands rejected a wildcard, a normalized duplicate, a 129th
entry and an unreadable file. All eight checks left the namespace ruleset
empty and created no journal.

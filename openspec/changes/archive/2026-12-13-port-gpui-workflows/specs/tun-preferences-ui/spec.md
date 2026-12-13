# Spec Delta

## MODIFIED Requirements

### Requirement: TUN preferences guard rollback re-entrancy and parse Run-with-bypass argv
TUN preference rollbacks SHALL suppress new edit events. The bypass account lookup SHALL run off the UI thread. Run with bypass SHALL preserve existing argument quoting and escaping, pass an argument vector without shell evaluation, reject malformed input before launch and report non-zero child exits.

#### Scenario: Quoted arguments in Run with bypass are preserved
- **WHEN** the user runs `curl -H "Accept: application/json" https://example.com` via `Run with bypass`
- **THEN** `v2ray-rs-run` SHALL receive `["curl", "-H", "Accept: application/json", "https://example.com"]` without splitting inside quotes

#### Scenario: Failed bypass command surfaces error toast
- **WHEN** a command launched via `Run with bypass` exits immediately with a non-zero status or spawn error
- **THEN** the UI SHALL surface an error toast naming the failure

#### Scenario: An incomplete quote is rejected
- **WHEN** a command contains an unmatched quote
- **THEN** the input SHALL stay available for correction, an error SHALL be shown and no child process SHALL start

#### Scenario: A rejected toggle rolls back
- **WHEN** a rejected edit restores the last committed state
- **THEN** the control SHALL update without submitting another save or grant

### Requirement: TUN preferences avoid widget reference cycles, main-thread probes, and untranslated verdicts
TUN refresh callbacks SHALL release closed views, ignore stale results and resolve helper and wrapper paths away from the UI thread. All capability verdicts SHALL have gettext catalog entries.

#### Scenario: Helper path resolution runs off the GTK main thread
- **WHEN** the user opens TUN preferences or clicks Grant
- **THEN** the existing wrapper, route and anti-DPI helper lookups SHALL run as blocking worker jobs off the UI thread

#### Scenario: All anti-DPI capability verdicts translate in ru_RU
- **WHEN** the Russian `.mo` catalog is inspected for the four anti-DPI capability verdicts
- **THEN** every `msgid` SHALL be present with a Russian translation

#### Scenario: A closed page receives a late probe
- **WHEN** preferences close and reopen against a different backend before an earlier probe returns
- **THEN** the old request SHALL neither retain the closed view nor change the new page's verdict

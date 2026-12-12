# Design

## Context

Preferences currently store one optional path in `AntiDpiConfig`. The session builder copies it to `AntiDpiRuntime`. Rule installation and engine startup pass it as `--hosts`. Both helper commands call `validate_inputs`; the engine normalizes file entries and matches exact names and label-delimited suffixes.

## Goals / Non-Goals

- Keep inline entries and the existing path independently editable. Reuse the settings persistence, snapshot, and helper validation paths.
- Leave strategy selection, packet coverage, firewall ownership, privileges, and the hostlist file format unchanged. Do not import file entries into settings or write back to the source file.

## Decisions

1. Store inline entries as a default-empty `domains` list in `[antidpi]`. Add a single-domain input, an Add action, and per-entry Remove actions. Commit through the existing settings callback. Keep one authoritative inline validation rule for UI, settings, and helper input. Trim surrounding whitespace, lowercase ASCII, and strip one final dot. Require nonempty LDH labels (ASCII letters, digits, and hyphens), 1–63 bytes per label, no leading or trailing hyphens, and at most 253 bytes total. Reject IP literals, duplicates after normalization, and lists over 128 entries. Leave legacy file parsing untouched.
2. Carry the list in the session snapshot and pass each domain as a separate `--host` argument to `install-rules` and `run`. Keep `--hosts PATH` unchanged. Bound the inline payload to less than 34 KiB of argument text. Reuse the helper's pre-mutation input validation for both sources. Prefer arguments over a merged temporary file: no new file ownership, storage, or cleanup path.
3. Load the file when configured even if inline entries exist, then combine both sources before the engine builds its normalized match set. No file and no inline entries yields no filter. A configured empty file still yields a filter. Reuse the existing host matcher and its QUIC exclusion instead of adding a separate matching path.

## Risks / Trade-offs

- Process arguments expose inline domain names to observers who can read the helper's command line. Document this and retain file-only settings for operators who prefer not to expose names there.
- An older helper does not recognize `--host`. Update the app and helper together. Never retry without inline entries after a helper rejects the option.
- Manual settings edits must not turn malformed inline input into an empty filter. Reject the invalid save or startup input without silently dropping the entries.

## Migration Plan

Older settings load with no inline entries and retain their file path and matching behavior. No migration rewrites the hostlist. To downgrade while preserving filtering, put the inline names into a hostlist file and configure its path first.

# Tasks

## 1. Verify the optional GTK frontend

- [ ] 1.1 Verify the documented locked release build on a GTK-capable Linux host. Confirm GTK starts with an isolated profile and GPUI is absent from the selected build.
- [ ] 1.2 Record the GTK-only check and test results and the all-features Clippy result for the tested revision. The jobs exist in `.github/workflows/ci.yml`. Launch the combined build on a disposable profile and verify only GPUI starts.

## 2. Verify release separation

- [ ] 2.1 At promotion, confirm the default build and packages work without GTK tooling or runtime libraries. Reuse the matching revision and package results from `switch-linux-releases-to-gpui` tasks 2.2 and 3.1.
- [ ] 2.2 At the next candidate review after the first published GPUI release, repeat package and rollback checks, including installer selection for `V2RAY_RS_VERSION<=0.22.1`. Record blocking regressions and exercise rollback on failure. Keep GTK source support in either case.

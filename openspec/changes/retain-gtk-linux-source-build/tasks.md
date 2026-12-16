# Tasks

## 1. Verify the optional GTK frontend

- [ ] 1.1 Verify the documented locked release build on a GTK-capable Linux host. Confirm GTK starts with an isolated profile and GPUI is absent from the selected build.
- [ ] 1.2 Confirm CI checks and tests the GTK-only frontend and checks both features together. Verify the combined build selects GPUI.

## 2. Verify release separation

- [ ] 2.1 At promotion, confirm the default build and packages work without GTK tooling or runtime libraries. Record the revision and link the package results from `switch-linux-releases-to-gpui`.
- [ ] 2.2 At the next release candidate review, repeat package and rollback checks, including installer selection for `V2RAY_RS_VERSION<=0.22.1`. Record blocking regressions and exercise rollback on failure. Keep GTK source support in either case.

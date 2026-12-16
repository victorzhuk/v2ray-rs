# Withdrawn tasks

Both tasks were cancelled when the project chose to retain GTK source builds.

## 1. Retire the temporary frontend choice

- 1.1 At the next release candidate review, repeat package and rollback checks and record the blocking issue count. Defer retirement on failure and exercise the rollback runbook.
- 1.2 After a passing review, remove GTK views, Relm4, obsolete GResource build steps and both frontend flags. Refresh the lockfile and remove obsolete CI and documentation paths. Verify default and all-features builds without GTK tooling, repeat the package matrix and retest historical installer selection (`V2RAY_RS_VERSION<=0.22.1`).

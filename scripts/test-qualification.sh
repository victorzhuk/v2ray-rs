#!/usr/bin/env bash
# Rehearses scripts/check-qualification.py against fixture reports and a
# plumbing-built git history.
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
checker="$repo/scripts/check-qualification.py"

work=$(mktemp -d /var/tmp/v2ray-rs-qualification.XXXXXX)
trap 'rm -rf "$work"' EXIT INT TERM

export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=Fixture
export GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=Fixture
export GIT_COMMITTER_EMAIL=fixture@example.invalid

git_repo="$work/repo"
mkdir -p "$work/reports" "$work/bin"

executable="$work/bin/v2ray-rs"
printf '#!/bin/sh\nexit 0\n' >"$executable"
chmod 0755 "$executable"
digest=$(sha256sum "$executable" | awk '{print $1}')

other_exe="$work/bin/other"
printf '#!/bin/sh\nexit 1\n' >"$other_exe"
chmod 0755 "$other_exe"

git init -q "$git_repo"
git -C "$git_repo" symbolic-ref HEAD refs/heads/main
blob() { git -C "$git_repo" hash-object -w --stdin; }

main_a=$(printf 'fn main() {}\n' | blob)
main_c=$(printf 'fn main() {}\n// changed\n' | blob)
src_tree_a=$(printf '100644 blob %s\tmain.rs\n' "$main_a" | git -C "$git_repo" mktree)
tree_a=$(printf '040000 tree %s\tsrc\n' "$src_tree_a" | git -C "$git_repo" mktree)
commit_a=$(git -C "$git_repo" commit-tree "$tree_a" -m "A")

A="$commit_a" DIGEST="$digest" OUT="$work/reports" python3 - <<'PY'
import json
import os

out = os.environ["OUT"]
revision = os.environ["A"]
digest = os.environ["DIGEST"]
logs = [f"G{i}.log" for i in range(1, 15)] + [
    "G15-soft.log",
    "G15-hard.log",
    "G16.log",
    "G17.log",
    "G18.log",
]


def gate(index, log, status="pass"):
    return {
        "id": log[:-4],
        "item": f"gate {index}",
        "status": status,
        "rc": "0" if status == "pass" else "1",
        "reason": "fixture",
        "log": log,
        "revision": revision,
        "candidate_sha256": digest,
        "baseline_path": "-",
        "baseline_sha256": "-",
    }


def report(filter_value="ALL", certified=True, gates=None, revision=revision, reason=None):
    if gates is None:
        gates = [gate(i + 1, name) for i, name in enumerate(logs)]
    if reason is None:
        reason = "all gates pass" if certified else "incomplete or failing gates"
    return {
        "generated": "2026-12-19T00:00:00+00:00",
        "attempt_id": "fixture",
        "filter": filter_value,
        "revision": revision,
        "candidate": {"path": "/work/bin/candidate/v2ray-rs", "sha256": digest},
        "discarded_stale_rows": 0,
        "certified": certified,
        "certification_reason": reason,
        "gates": gates,
    }


def write(name, data):
    with open(os.path.join(out, name), "w", encoding="utf-8") as handle:
        json.dump(data, handle, indent=2)
        handle.write("\n")


write("good.json", report())
write(
    "failed.json",
    report(
        certified=False,
        gates=[gate(1, logs[0], status="unmeasured")]
        + [gate(i, name) for i, name in enumerate(logs[1:], start=2)],
        reason="incomplete or failing gates: G1=unmeasured",
    ),
)
write(
    "partial.json",
    report(
        filter_value="G1",
        gates=[gate(i, name) for i, name in enumerate(logs[:18], start=1)],
    ),
)
write("missing-history.json", report(revision="1" * 40))
PY

tasks_blob=$(printf '# tasks\n' | blob)
report_blob=$(git -C "$git_repo" hash-object -w "$work/reports/good.json")
qual_tree=$(printf '100644 blob %s\tv1.json\n' "$report_blob" | git -C "$git_repo" mktree)
docs_tree=$(printf '040000 tree %s\tqualification\n' "$qual_tree" | git -C "$git_repo" mktree)
x_tree=$(printf '100644 blob %s\ttasks.md\n' "$tasks_blob" | git -C "$git_repo" mktree)
changes_tree=$(printf '040000 tree %s\tx\n' "$x_tree" | git -C "$git_repo" mktree)
openspec_tree=$(printf '040000 tree %s\tchanges\n' "$changes_tree" | git -C "$git_repo" mktree)
tree_b=$(printf '040000 tree %s\tdocs\n040000 tree %s\topenspec\n040000 tree %s\tsrc\n' \
    "$docs_tree" "$openspec_tree" "$src_tree_a" | git -C "$git_repo" mktree)
commit_b=$(git -C "$git_repo" commit-tree "$tree_b" -p "$commit_a" -m "B")

src_tree_c=$(printf '100644 blob %s\tmain.rs\n' "$main_c" | git -C "$git_repo" mktree)
tree_c=$(printf '040000 tree %s\tdocs\n040000 tree %s\topenspec\n040000 tree %s\tsrc\n' \
    "$docs_tree" "$openspec_tree" "$src_tree_c" | git -C "$git_repo" mktree)
commit_c=$(git -C "$git_repo" commit-tree "$tree_c" -p "$commit_b" -m "C")

set_head() { git -C "$git_repo" update-ref refs/heads/main "$1"; }

failures=0
check_case() {
    local name=$1 want_status=$2 want_output=$3
    shift 3
    local output status=0
    output=$(python3 "$checker" "$@" 2>&1) || status=$?
    if [ "$status" -ne "$want_status" ] || [[ "$output" != *"$want_output"* ]]; then
        printf 'FAIL - %s: exit=%s output=%s\n' "$name" "$status" "$output"
        failures=$((failures + 1))
    else
        printf 'ok - %s\n' "$name"
    fi
}

set_head "$commit_b"
check_case "missing report" 1 "missing" \
    --report "$work/reports/absent.json" --executable "$executable" --repo "$git_repo"

check_case "failing gate" 1 "failed" \
    --report "$work/reports/failed.json" --executable "$executable" --repo "$git_repo"

check_case "partial report" 1 "partial" \
    --report "$work/reports/partial.json" --executable "$executable" --repo "$git_repo"

set_head "$commit_c"
check_case "mismatched revision at HEAD" 1 "mismatched: revision" \
    --report "$work/reports/good.json" --executable "$executable" --repo "$git_repo"

set_head "$commit_b"
check_case "mismatched revision not in history" 1 "mismatched: revision" \
    --report "$work/reports/missing-history.json" --executable "$executable" --repo "$git_repo"

check_case "mismatched candidate digest" 1 "mismatched: candidate digest" \
    --report "$work/reports/good.json" --executable "$other_exe" --repo "$git_repo"

check_case "accepted report" 0 "accepted" \
    --report "$work/reports/good.json" --executable "$executable" --repo "$git_repo"

exit "$failures"

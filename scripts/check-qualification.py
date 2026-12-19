#!/usr/bin/env python3
"""Verify that a qualification report certifies the staged release executable."""

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys

EXPECTED_LOGS = tuple(
    [f"G{i}.log" for i in range(1, 15)]
    + ["G15-soft.log", "G15-hard.log", "G16.log", "G17.log", "G18.log"]
)
GATE_COUNT = 19
REVISION_RE = re.compile(r"^[0-9a-f]{40}$")


def reject(kind, detail):
    detail = detail.replace("\r\n", " ").replace("\n", " ").replace("\r", " ")
    print(f"qualification report {kind}: {detail}", file=sys.stderr)
    sys.exit(1)


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", repo, *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def failing_gates(gates):
    labels = []
    for gate in gates:
        if not isinstance(gate, dict) or gate.get("status") != "pass":
            if isinstance(gate, dict):
                label = gate.get("id") or gate.get("log") or "?"
                status = gate.get("status") or "missing"
            else:
                label, status = "?", "invalid"
            labels.append(f"{label}={status}")
    return labels


def gate_label(gate):
    return gate.get("log") or gate.get("id") or "?"


def main():
    parser = argparse.ArgumentParser(
        description="Check a qualification report against the repository and executable."
    )
    parser.add_argument("--report", required=True, help="path to the qualification report JSON")
    parser.add_argument("--executable", required=True, help="path to the release executable")
    parser.add_argument(
        "--repo",
        default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        help="repository root (default: two levels above this script)",
    )
    args = parser.parse_args()

    if not os.path.isfile(args.report):
        reject("missing", args.report)

    try:
        with open(args.report, encoding="utf-8") as handle:
            report = json.load(handle)
    except (OSError, ValueError) as exc:
        reject("failed", f"invalid JSON ({exc})")

    if not isinstance(report, dict):
        reject("failed", "report is not a JSON object")

    gates = report.get("gates")
    gate_list = gates if isinstance(gates, list) else []
    if not isinstance(gates, list) or report.get("certified") is not True:
        reason = report.get("certification_reason")
        if not isinstance(reason, str) or not reason.strip():
            reason = ", ".join(failing_gates(gate_list))
        if not reason:
            reason = "certified is not true"
        reject("failed", reason)

    bad_gates = failing_gates(gates)
    if bad_gates:
        reject("failed", ", ".join(bad_gates))

    filter_value = report.get("filter")
    for gate in gates:
        if not isinstance(gate, dict) or not isinstance(gate.get("log"), str):
            reject("partial", f"filter={filter_value} gates={len(gates)}")
    logs = [gate["log"] for gate in gates]
    if (
        filter_value != "ALL"
        or len(gates) != GATE_COUNT
        or len(logs) != GATE_COUNT
        or set(logs) != set(EXPECTED_LOGS)
    ):
        reject("partial", f"filter={filter_value} gates={len(gates)}")

    revision = report.get("revision")
    candidate = report.get("candidate")
    candidate_sha = candidate.get("sha256") if isinstance(candidate, dict) else None
    if not isinstance(revision, str) or not REVISION_RE.match(revision):
        reject(
            "mismatched",
            f"revision or candidate digest {revision!r} is not a full commit id",
        )
    if not isinstance(candidate_sha, str) or not candidate_sha:
        reject("mismatched", "candidate digest missing from report")
    for gate in gates:
        gate_revision = gate.get("revision")
        if not isinstance(gate_revision, str) or not REVISION_RE.match(gate_revision):
            reject(
                "mismatched",
                f"revision or candidate digest {gate_revision!r} is not a full commit id for {gate_label(gate)}",
            )
    short = revision[:12]

    ancestor = git(args.repo, "merge-base", "--is-ancestor", revision, "HEAD")
    if ancestor.returncode != 0:
        reject("mismatched", f"revision {short} is not an ancestor of HEAD")

    diff = git(
        args.repo,
        "diff",
        "--quiet",
        revision,
        "HEAD",
        "--",
        ".",
        ":(exclude)docs/qualification",
        ":(exclude)openspec",
    )
    if diff.returncode != 0:
        reject(
            "mismatched",
            f"revision {short} differs from HEAD outside docs/qualification and openspec",
        )

    for gate in gates:
        gate_revision = gate.get("revision")
        if gate_revision != revision:
            reject(
                "mismatched",
                f"revision {short} is not the gate revision recorded by {gate_label(gate)}",
            )

    for gate in gates:
        gate_sha = gate.get("candidate_sha256")
        if gate_sha != candidate_sha:
            reject(
                "mismatched",
                f"candidate digest {candidate_sha[:12]} is not the gate digest recorded by {gate_label(gate)}",
            )

    try:
        executable_sha = sha256_file(args.executable)
    except OSError as exc:
        reject("mismatched", f"candidate digest cannot read executable {args.executable}: {exc}")
    if executable_sha != candidate_sha:
        reject(
            "mismatched",
            f"candidate digest {executable_sha[:12]} does not match report {candidate_sha[:12]}",
        )

    print(
        f"qualification report accepted: revision {short} candidate {candidate_sha[:12]}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

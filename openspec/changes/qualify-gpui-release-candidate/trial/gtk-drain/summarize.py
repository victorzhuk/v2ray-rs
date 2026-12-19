"""Render one Markdown table from every probe record under a directory.

A record is a file named record.json; the sampler and capture documents next
to it are inputs of the record, not records of their own.
"""

import argparse
import json
import os
import sys

CONDITION_KEYS = (
    ("capture", "capture"),
    ("capture_fps", "capture_fps"),
    ("sway_renderer", "sway_renderer"),
    ("sway_mode", "sway_mode"),
    ("gsk_renderer", "gsk_renderer"),
    ("wayland_debug", "wayland_debug"),
    ("nested", "nested"),
)


def records(root):
    for dirpath, _dirs, files in os.walk(root):
        if "record.json" not in files:
            continue
        path = os.path.join(dirpath, "record.json")
        try:
            with open(path) as fh:
                yield path, json.load(fh)
        except (OSError, ValueError) as err:
            print(f"skipping {path}: {err}", file=sys.stderr)


def cell(value, digits=1):
    if value is None or value == "":
        return "-"
    if isinstance(value, bool):
        return str(value)
    if isinstance(value, float):
        return f"{value:.{digits}f}"
    return str(value)


def conditions(record):
    values = record.get("conditions") or {}
    parts = []
    for key, label in CONDITION_KEYS:
        value = values.get(key)
        if value in (None, "", "0"):
            continue
        parts.append(f"{label}={value}")
    cpu_max = values.get("cpu_max")
    if cpu_max and cpu_max != "unknown":
        parts.append(f"cpu_max={cpu_max.replace(' ', '/')}")
    for output in record.get("outer_outputs") or []:
        refresh = output.get("refresh_mhz")
        hertz = f"{refresh / 1000:.0f}Hz" if isinstance(refresh, (int, float)) else "?"
        parts.append(f"outer={output.get('name')} "
                     f"{output.get('width')}x{output.get('height')}@{hertz}")
    return ", ".join(parts) if parts else "none"


def row(record):
    workload = record.get("workload") or {}
    sampler = (record.get("sampler") or {}).get("summary") or {}
    capture = record.get("capture") or {}
    callbacks = record.get("frame_callbacks") or {}
    return [
        cell(record.get("config")),
        cell(record.get("rung")),
        cell(record.get("build")),
        conditions(record),
        cell(workload.get("log_lines_t1"), 0),
        cell(workload.get("log_lines_t2"), 0),
        cell(workload.get("log_lines_per_s")),
        cell(workload.get("probe_updates_per_s")),
        cell(sampler.get("main_cpu_pct_mean")),
        cell(callbacks.get("per_s")),
        cell(capture.get("achieved_fps")),
        cell(record.get("status")),
        cell(record.get("reason")),
    ]


HEADER = ["config", "rung", "build", "conditions", "lines t1", "lines t2", "lines/s",
          "updates/s", "main cpu %", "frame cb/s", "capture fps", "status", "reason"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", nargs="?", default="/work/out/gtk-drain")
    parser.add_argument("--out", default="")
    args = parser.parse_args()

    lines = ["| " + " | ".join(HEADER) + " |",
             "| " + " | ".join("---" for _ in HEADER) + " |"]
    found = 0
    for path, record in sorted(records(args.root), key=lambda item: item[0]):
        found += 1
        lines.append("| " + " | ".join(row(record)) + " |")
    if not found:
        print(f"no record.json under {args.root}", file=sys.stderr)
        return 1
    table = "\n".join(lines) + "\n"
    if args.out:
        with open(args.out, "w") as fh:
            fh.write(table)
    sys.stdout.write(table)
    return 0


if __name__ == "__main__":
    sys.exit(main())

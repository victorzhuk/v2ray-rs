"""Sample per-thread CPU time from /proc/<pid>/task/*/stat at a fixed interval.

The main thread is the thread whose tid equals the pid. The document holds
every sample plus a summary: main thread CPU, whole process CPU, the share of
samples in which the main thread was running, and the busiest threads.
"""

import argparse
import json
import os
import signal
import sys
import time

TICKS = os.sysconf("SC_CLK_TCK")


def read_stat(pid, tid):
    try:
        with open(f"/proc/{pid}/task/{tid}/stat", "rb") as fh:
            raw = fh.read()
    except OSError:
        return None
    try:
        head, rest = raw.rsplit(b")", 1)
        name = head.split(b"(", 1)[1].decode("utf-8", "replace")
        fields = rest.split()
        return {
            "name": name,
            "state": fields[0].decode("utf-8", "replace"),
            "utime": int(fields[11]),
            "stime": int(fields[12]),
        }
    except (IndexError, ValueError):
        return None


def read_wchan(pid, tid):
    try:
        with open(f"/proc/{pid}/task/{tid}/wchan") as fh:
            return fh.read().strip()
    except OSError:
        return None


def snapshot(pid):
    try:
        tids = sorted(int(name) for name in os.listdir(f"/proc/{pid}/task"))
    except (OSError, ValueError):
        return None
    threads = {}
    for tid in tids:
        stat = read_stat(pid, tid)
        if stat is not None:
            threads[tid] = stat
    return threads or None


def mean(values):
    return round(sum(values) / len(values), 2) if values else None


def summarize(samples, pid):
    main = [sample["main"] for sample in samples if sample.get("main")]
    totals = [sum(thread["cpu_pct"] for thread in sample["threads"].values())
              for sample in samples]
    per_thread = {}
    for sample in samples:
        for tid, thread in sample["threads"].items():
            per_thread.setdefault(tid, {"name": thread["name"], "values": []})["values"].append(
                thread["cpu_pct"])
    top = sorted(
        ({"tid": int(tid), "name": entry["name"], "cpu_pct_mean": mean(entry["values"])}
         for tid, entry in per_thread.items()),
        key=lambda item: -(item["cpu_pct_mean"] or 0.0),
    )[:8]
    running = [1 if thread["state"] == "R" else 0 for thread in main]
    return {
        "main_tid": pid,
        "main_cpu_pct_mean": mean([thread["cpu_pct"] for thread in main]),
        "main_cpu_pct_max": max((thread["cpu_pct"] for thread in main), default=None),
        "process_cpu_pct_mean": mean(totals),
        "process_cpu_pct_max": max(totals, default=None),
        "main_running_fraction": round(sum(running) / len(running), 3) if running else None,
        "threads_seen": len(per_thread),
        "top_threads": top,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--interval", type=float, default=1.0)
    parser.add_argument("--duration", type=float, default=120.0)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    stop = False

    def handle(_signum, _frame):
        nonlocal stop
        stop = True

    signal.signal(signal.SIGTERM, handle)
    signal.signal(signal.SIGINT, handle)

    samples = []
    exited = False
    previous = None
    start = time.monotonic()
    while not stop and time.monotonic() - start < args.duration:
        now = time.monotonic()
        current = snapshot(args.pid)
        if current is None:
            exited = True
            break
        if previous is not None:
            elapsed = now - previous[0]
            if elapsed > 0:
                entry = {"t_s": round(now - start, 3), "threads": {}}
                for tid, stat in current.items():
                    before = previous[1].get(tid)
                    if before is None:
                        continue
                    ticks = (stat["utime"] - before["utime"]) + (stat["stime"] - before["stime"])
                    entry["threads"][str(tid)] = {
                        "name": stat["name"],
                        "state": stat["state"],
                        "cpu_pct": round(100.0 * ticks / TICKS / elapsed, 2),
                    }
                entry["main"] = entry["threads"].get(str(args.pid))
                entry["main_wchan"] = read_wchan(args.pid, args.pid) if entry["main"] else None
                samples.append(entry)
        previous = (now, current)
        time.sleep(args.interval)

    document = {
        "pid": args.pid,
        "interval_s": args.interval,
        "samples": len(samples),
        "exited": exited,
        "summary": summarize(samples, args.pid),
        "sample_log": samples,
    }
    with open(args.out, "w") as fh:
        json.dump(document, fh, indent=2)
        fh.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())

"""Repeat the harness capture for the length of one probe run.

The capture source is the harness one: grim on the outer sway surface for the
Wayland rungs and the ffmpeg x11grab stream on xvfb. The run counts frames and
records the achieved rate; it keeps no pixels.
"""

import argparse
import json
import os
import signal
import subprocess
import sys
import time

sys.dont_write_bytecode = True


def load_harness(lib_dir):
    if lib_dir not in sys.path:
        sys.path.insert(0, lib_dir)
    import latency_capture

    return latency_capture


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--backend", required=True)
    parser.add_argument("--app-id", required=True)
    parser.add_argument("--title", default="")
    parser.add_argument("--fps", type=float, default=0.0)
    parser.add_argument("--duration", type=float, default=120.0)
    parser.add_argument("--out", required=True)
    parser.add_argument("--ready-file", default="")
    parser.add_argument("--lib-dir", default="/work/fullapp")
    parser.add_argument("--no-pin", action="store_true")
    args = parser.parse_args()

    stop = False

    def handle(_signum, _frame):
        nonlocal stop
        stop = True

    signal.signal(signal.SIGTERM, handle)
    signal.signal(signal.SIGINT, handle)

    result = {
        "backend": args.backend,
        "app_id": args.app_id,
        "fps_target": args.fps,
        "duration_target_s": args.duration,
        "rect": None,
        "source": None,
        "command": None,
        "display": None,
        "ready": False,
        "frames": 0,
        "errors": [],
    }
    stamps = []
    exit_code = 2
    try:
        harness = load_harness(args.lib_dir)
        match = harness.window(args.backend, args.app_id, args.title) if args.no_pin else \
            harness.wait_window(args.backend, args.app_id, args.title)
        if not match:
            raise harness.CaptureError("no window for the capture load")
        rect = match[0]
        result["rect"] = list(rect)

        stream = None
        command = None
        env = None
        if args.backend == "xvfb":
            result["source"] = "ffmpeg x11grab stream"
            result["display"] = os.environ.get("DISPLAY", ":99")
            stream = harness.frames(args.backend, rect)
        else:
            command, env = harness.capture_command(args.backend, rect)
            result["source"] = "grim on the outer sway surface" \
                if args.backend == "niri" and os.environ.get("QUAL_NIRI_NESTED") == "1" \
                else "grim"
            result["command"] = command
            result["display"] = (env or {}).get("WAYLAND_DISPLAY",
                                                os.environ.get("WAYLAND_DISPLAY"))

        if args.ready_file:
            with open(args.ready_file, "w") as fh:
                json.dump({"rect": list(rect)}, fh)
        result["ready"] = True

        start = time.monotonic()
        period = 1.0 / args.fps if args.fps > 0 else 0.0
        if stream is not None:
            try:
                for _stamp, _size, _pixels in stream:
                    stamps.append(time.monotonic())
                    result["frames"] += 1
                    if stop or stamps[-1] - start >= args.duration:
                        break
            finally:
                stream.close()
        else:
            while not stop:
                began = time.monotonic()
                if began - start >= args.duration:
                    break
                try:
                    subprocess.check_output(command, env=env, timeout=5)
                except (OSError, subprocess.SubprocessError) as err:
                    result["errors"].append(str(err))
                    break
                stamps.append(time.monotonic())
                result["frames"] += 1
                if period:
                    spent = time.monotonic() - began
                    if spent < period:
                        time.sleep(period - spent)
        exit_code = 0 if result["frames"] else 2
    except Exception as err:  # the record keeps the reason for a failed load
        result["errors"].append(f"{type(err).__name__}: {err}")

    if stamps:
        span = stamps[-1] - stamps[0]
        result["duration_s"] = round(span, 3)
        result["mean_interval_s"] = round(span / (len(stamps) - 1), 4) if len(stamps) > 1 else None
        result["achieved_fps"] = round((len(stamps) - 1) / span, 2) if span > 0 else None
    else:
        result["duration_s"] = 0.0
        result["mean_interval_s"] = None
        result["achieved_fps"] = None

    try:
        with open(args.out, "w") as fh:
            json.dump(result, fh, indent=2)
            fh.write("\n")
    except OSError as err:
        print(f"cannot write {args.out}: {err}", file=sys.stderr)
        return 2
    return exit_code


if __name__ == "__main__":
    sys.exit(main())

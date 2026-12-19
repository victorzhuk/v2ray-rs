"""Calibrate and score timestamped input against a bounded stream of gray frames."""

from contextlib import closing, contextmanager
from dataclasses import dataclass
import json
import math
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
from threading import Event, Lock, Thread
import time

from latency_capture import CaptureError, VIEWPORT, frames, wait_window, window
from xvfb_crops import CropDetector

NS = 1_000_000_000
MS = 1_000_000
PERIOD = 280 * MS
WINDOW = 1500 * MS
FEEDER_GAP = 500 * MS
FEEDER_TIMEOUT = 10 * NS
TRAINING = 10 * NS
XVFB_TRAINING = 30 * NS
XVFB_FLOOR_MODE = "rate"
NOMINAL_LOG_RATE = 200
NOMINAL_PROBE_RATE = 100
BASELINE_MIN_LOG_RATE = 100
BASELINE_MIN_PROBE_RATE = 50
# Owner decision C1: a CPU-bound GTK baseline below its feed floor is saturated.
BASELINE_MIN_MAIN_CPU_PCT = 90
CLK_TCK = os.sysconf("SC_CLK_TCK")
# Each frame costs one grim process, one screencopy copy and a PPM over a pipe,
# so the capture interval grows with the frame's pixels. The X11 and sway legs
# capture 1280x698. Crop every region to that budget, because a larger window
# or a fractional output scale captures several times the pixels and trips the
# 40 ms floor on capture cost alone.
CAPTURE_MAX = VIEWPORT
X11 = ("xvfb", "xwayland")
X_STEPS = ("expand", "scroll", "edit", "cancel", "retry-open")
WL_STEPS = ("prefs-open", "focus-next", "activate", "cancel", "retry-open", "retry-close")


class Unmeasured(Exception):
    def __init__(self, reason, evidence=None):
        super().__init__(reason)
        self.evidence = evidence


class ControlFailure(Exception):
    pass


@dataclass
class Stamp:
    ts: int
    step: str
    cutoff: int
    omitted: bool = False
    tool_ms: float | None = None
    latency_ms: float | None = None
    diff: int = 0
    matched_step: str | None = None
    changed: int = 0
    crop_saved: bool = False


def dump(path, data):
    path = Path(path)
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n")
    tmp.replace(path)


def percentile(values, p):
    if not values:
        return None
    return sorted(values)[math.ceil(len(values) * p) - 1]


def stats(values):
    return {"p50_ms": percentile(values, 0.50), "p95_ms": percentile(values, 0.95)}


def changed_bytes(bits, size):
    return size - bits.to_bytes(size, "little").count(0) if bits else 0


VK_FIFO = os.environ.get("QUAL_VK_FIFO")
VK_CODES = {"comma": 51, "tab": 15, "space": 57, "escape": 1}
VK_MOD_CODES = {"ctrl": 29}
VK_MOD_MASKS = {"ctrl": 4}


def vk_write(fd, line):
    os.write(fd, (line + "\n").encode())


def vk_sequence(tokens):
    if not VK_FIFO:
        raise Unmeasured("virtual keyboard FIFO is not configured")
    fd = os.open(VK_FIFO, os.O_WRONLY)
    try:
        for token in tokens:
            parts = token.split("+")
            key = parts[-1]
            mods = parts[:-1]
            for mod in mods:
                vk_write(fd, f"key {VK_MOD_CODES[mod]} 1")
            if mods:
                mask = 0
                for mod in mods:
                    mask |= VK_MOD_MASKS[mod]
                vk_write(fd, f"mods {mask}")
                time.sleep(0.015)
            code = VK_CODES[key]
            vk_write(fd, f"key {code} 1")
            time.sleep(0.015)
            vk_write(fd, f"key {code} 0")
            time.sleep(0.015)
            if mods:
                vk_write(fd, "mods 0")
                for mod in reversed(mods):
                    vk_write(fd, f"key {VK_MOD_CODES[mod]} 0")
                time.sleep(0.01)
    finally:
        os.close(fd)


def inject(cmd, timeout=1.5):
    if cmd[0] == "@vk":
        vk_sequence(cmd[1:])
    else:
        subprocess.run(cmd, check=True, timeout=timeout)


def commands(backend, build, rect, wid):
    if backend in X11:
        width, height = rect[2], rect[3]

        def click_at(x, y, *args):
            return ["xdotool", "mousemove", "--window", wid, str(x), str(y), "click", *args]

        def wheel(button):
            # One timestamp per wheel click: every click is its own scored action.
            return click_at(width // 2, height * 2 // 5, "--delay", "0", str(button))

        # Window-relative centres of the first subscription row: the expand
        # button sits at the left edge, the edit button 167 px from the right
        # edge of the 1080 px reference window.
        if build == "gtk":
            row_y = 171
            expand_x = width - 32
            # GTK's Add Subscription button opens an in-window dialog that
            # Escape closes; the row edit popover opens a separate Wayland
            # window and tilts the main window during the control sequence.
            edit = click_at(width - 25, 115, "--delay", "0", "1")
        else:
            row_y = 124
            expand_x, edit_x = 49, width - 167
            edit = click_at(edit_x, row_y, "--delay", "0", "1")
        return dict(zip(X_STEPS, [
            [click_at(expand_x, row_y, "--delay", "0", "1")],
            [wheel(5), wheel(5), wheel(5), wheel(4), wheel(4), wheel(4)],
            [edit],
            [["xdotool", "key", "--delay", "0", "Escape"]],
            [edit],
        ]))
    if VK_FIFO:
        prefs = ["@vk", "ctrl+comma"]
        focus_next = ["@vk", "tab"]
        activate = ["@vk", "space"]
        escape = ["@vk", "escape"]
        # GTK's Space can open a focused row popover; Escape closes the
        # popover first, so a second Escape closes the preferences dialog.
        cancel = ["@vk", "escape", "escape"] if build == "gtk" else escape
    else:
        # Let the compositor install the virtual keymap before sending the keys.
        prefs = ["wtype", "-s", "3", "-M", "ctrl", "-s", "2",
                 "-P", "comma", "-s", "3", "-p", "comma", "-m", "ctrl"]
        focus_next = ["wtype", "-s", "3", "-P", "Tab", "-s", "3", "-p", "Tab"]
        activate = ["wtype", "-s", "3", "-P", "space", "-s", "3", "-p", "space"]
        escape = ["wtype", "-s", "3", "-P", "Escape", "-s", "3", "-p", "Escape"]
        cancel = (["wtype", "-s", "3", "-P", "Escape", "-s", "3", "-p", "Escape",
                   "-s", "3", "-P", "Escape", "-s", "3", "-p", "Escape"]
                  if build == "gtk" else escape)
    return dict(zip(WL_STEPS, [
        [prefs], [focus_next], [activate], [cancel], [prefs], [escape],
    ]))


def action_plan(cmds):
    return [(step, cmd) for step, batch in cmds.items() for cmd in batch]


def prime(backend):
    """Prime X11 pointer warping or attach a virtual keyboard for key bursts."""
    if backend in X11:
        # The first relative warp after window mapping is ignored under
        # Xwayland; one absolute move makes later window-relative warps stick.
        subprocess.run(["xdotool", "mousemove", "0", "0"], check=True, timeout=3)
        return
    if VK_FIFO:
        return
    subprocess.run(["wtype", "-s", "300", "-M", "ctrl", "-s", "200", "-k", "comma",
                    "-s", "200", "-m", "ctrl"], check=True, timeout=5)
    subprocess.run(["wtype", "-s", "150", "-k", "Escape"], check=True, timeout=5)
    time.sleep(0.5)


def noise_stamps(start, duration, step):
    return [Stamp(ts, step, ts + PERIOD, omitted=True)
            for ts in range(start, start + duration - PERIOD + 1, PERIOD)]


@contextmanager
def inputs(start, duration, period, plan, once=False, omit=None, x11=False):
    stamps, errors = [], []
    stop = Event()
    lock = Lock()
    cancel_cmd = next((cmd for step, cmd in plan if step == "cancel"), None)

    def wait_until(ts):
        return not stop.wait(max(0, (ts - time.monotonic_ns()) / NS))

    def drive():
        end = start + duration
        next_ts = start
        index = 0
        while next_ts + period <= end and (not once or index < len(plan)):
            if not wait_until(next_ts):
                return
            step, command = plan[index % len(plan)]
            skipped = omit == index
            reset = x11 and step == "retry-open" and not skipped
            # The first GPUI Tab selects Close. Move past it and System before
            # the timed focus-next selects Network. Keep setup out of both stamps.
            setup = not x11 and step == "prefs-open" and not skipped
            with lock:
                ts = time.monotonic_ns()
                stamp = Stamp(ts, step, min(ts + WINDOW, end), omitted=skipped)
                stamps.append(stamp)
            # Close the X11 editor before the next cycle and leave the frame
            # 90 ms to settle so its repaint cannot land in the next window.
            reset_at = ts + (period - 90 * MS if period == PERIOD else WINDOW + 10 * MS)
            if not skipped:
                inject(command)
                stamp.tool_ms = (time.monotonic_ns() - ts) / MS
                if stamp.tool_ms * MS >= period:
                    raise Unmeasured(f"input injector exceeded {period / MS:g} ms cadence")
            if (reset or setup) and wait_until(next_ts + period - 100 * MS if setup else reset_at):
                with lock:
                    stamp.cutoff = min(stamp.cutoff, time.monotonic_ns())
                if setup:
                    action = ["@vk", "tab", "tab"] if VK_FIFO else [
                        "wtype", "-s", "8", "-k", "Tab", "-s", "18", "-k", "Tab"]
                else:
                    action = cancel_cmd
                inject(action)
            next_ts += period
            index += 1

    def worker():
        try:
            drive()
        except (OSError, subprocess.SubprocessError, Unmeasured) as err:
            errors.append(err)

    thread = Thread(target=worker)
    thread.start()
    try:
        yield stamps, lock
    finally:
        stop.set()
        thread.join()
    if errors:
        raise Unmeasured(f"input injection failed: {errors[0]}")


def read_workload_stats(stats_path, timeout=2.0):
    deadline = time.monotonic() + timeout
    last_err = None
    while time.monotonic() < deadline:
        try:
            data = json.loads(stats_path.read_text())
            if "log_lines" in data and "probe_updates" in data:
                return int(data["log_lines"]), int(data["probe_updates"])
        except (OSError, ValueError) as err:
            last_err = err
        time.sleep(0.05)
    raise Unmeasured(f"workload stats unavailable at {stats_path}: {last_err}")


def feeder_ready(stats_path):
    deadline = time.monotonic_ns() + FEEDER_TIMEOUT
    first = None
    while time.monotonic_ns() < deadline:
        remaining = max(0.05, min(0.5, (deadline - time.monotonic_ns()) / NS))
        try:
            logs, probes = read_workload_stats(stats_path, remaining)
        except Unmeasured:
            continue
        now = time.monotonic_ns()
        if first is None:
            first = (now, logs, probes)
        elif now - first[0] >= FEEDER_GAP and logs > first[1] and probes > first[2]:
            return now
        time.sleep(0.05)
    raise Unmeasured(f"workload feeder did not advance at {stats_path}")


def capture_rect(rect):
    """Crop a window rect to the capture budget, keeping its top-left corner."""
    x, y, w, h = rect
    return x, y, min(w, CAPTURE_MAX[0]), min(h, CAPTURE_MAX[1])


def main_thread_ticks(pid):
    """CPU ticks of the main thread, or None when its stat line is unreadable."""
    try:
        with open(f"/proc/{pid}/task/{pid}/stat", "rb") as fh:
            fields = fh.read().rsplit(b")", 1)[1].split()
        return int(fields[11]) + int(fields[12])
    except (OSError, IndexError, ValueError):
        return None


@contextmanager
def phase(backend, rect, duration, stats_path, build=None, workload_off=False,
          allow_saturated=False):
    """Supply one stream, including a baseline frame before the first stamp."""
    entered = time.monotonic_ns()
    ready = entered if workload_off else feeder_ready(stats_path)
    feeder_offset_ms = (ready - entered) / MS
    intervals = []
    with closing(frames(backend, capture_rect(rect))) as stream:
        first_ts, shape, data = next(stream)
        start = time.monotonic_ns() + 100 * MS
        end = start + duration
        logs_0, probes_0 = (0, 0) if workload_off else read_workload_stats(stats_path)
        load_start = time.monotonic_ns()
        pid = os.environ.get("QUAL_APP_PID")
        ticks_0 = main_thread_ticks(pid) if pid else None

        def samples():
            previous = first_ts
            yield first_ts, data
            for ts, new_shape, gray in stream:
                if new_shape != shape:
                    raise Unmeasured("capture dimensions changed")
                if ts >= start:
                    intervals.append((ts - previous) / MS)
                yield ts, gray
                if ts >= end:
                    break
                previous = ts

        evidence = {"shape": shape, "feeder_offset_ms": feeder_offset_ms,
                    "duration_s": duration / NS}
        yield start, samples(), evidence
        time.sleep(0.12)
        logs_1, probes_1 = (0, 0) if workload_off else read_workload_stats(stats_path)
        elapsed = (time.monotonic_ns() - load_start) / NS
        ticks_1 = main_thread_ticks(pid) if pid else None
        main_cpu = None if None in (ticks_0, ticks_1) else round(
            100 * (ticks_1 - ticks_0) / CLK_TCK / elapsed, 2)
        log_rate = 0.0 if workload_off else (logs_1 - logs_0) / elapsed
        probe_rate = 0.0 if workload_off else (probes_1 - probes_0) / elapsed
        baseline = build == "gtk"
        min_log = BASELINE_MIN_LOG_RATE if baseline else NOMINAL_LOG_RATE
        min_probe = BASELINE_MIN_PROBE_RATE if baseline else NOMINAL_PROBE_RATE
        below_floor = not workload_off and (log_rate < min_log or probe_rate < min_probe)
        saturated = bool(baseline and below_floor and allow_saturated
                         and main_cpu is not None and main_cpu >= BASELINE_MIN_MAIN_CPU_PCT)
        evidence.update({
            "capture_interval": stats(intervals),
            "load_lines_per_s": log_rate,
            "probe_updates_per_s": probe_rate,
            "log_floor_lines_per_s": min_log,
            "probe_floor_updates_per_s": min_probe,
            "main_cpu_pct_mean": main_cpu,
            "baseline_saturated": saturated,
            "workload_log_lines": logs_1 - logs_0,
            "workload_probe_updates": probes_1 - probes_0,
        })
    if not saturated and not workload_off and log_rate < min_log:
        raise Unmeasured(f"log workload below {min_log} lines/s ({log_rate:.1f}/s)", evidence)
    if not saturated and not workload_off and probe_rate < min_probe:
        raise Unmeasured(f"keyed probe workload below {min_probe} updates/s ({probe_rate:.1f}/s)", evidence)
    if not intervals or evidence["capture_interval"]["p95_ms"] > 40:
        raise Unmeasured("capture too slow", evidence)


def detect(samples, stamps, masks, lock=None, crops=None):
    """Track only the previous frame and the reference for the active stamp."""
    previous = ref = None
    ref_bytes = None
    active = None
    next_stamp = 0
    lock = lock or Lock()
    relevant = ()
    floors = {}
    for ts, gray in samples:
        new_ref = False
        with lock:
            while next_stamp < len(stamps) and stamps[next_stamp].ts <= ts:
                active = stamps[next_stamp]
                next_stamp += 1
                new_ref = True
            pending = active is not None and active.ts < ts <= active.cutoff
        if new_ref:
            if masks is not None:
                if active.step == "*":
                    relevant = tuple(masks.items())
                elif active.step in masks:
                    relevant = ((active.step, masks[active.step]),)
                else:
                    relevant = ()
            keep = previous is not None and (masks is None or relevant)
            ref_bytes = previous if keep else None
            ref = int.from_bytes(ref_bytes, "little") if ref_bytes is not None else None
        if pending and ref is not None:
            if masks is None:
                active.diff |= int.from_bytes(gray, "little") ^ ref
            elif crops is not None:
                if active.latency_ms is None:
                    delta = int.from_bytes(gray, "little") ^ ref
                    for step, _ in relevant:
                        if step not in crops.steps:
                            continue
                        changed = changed_bytes(delta & crops.region(step), len(gray))
                        if (active.step == "*" and active.omitted
                                and not active.crop_saved
                                and changed >= crops.old_floor(step)):
                            crops.candidate(step, ref_bytes, gray, changed)
                            active.crop_saved = True
                        if changed >= crops.floor(step):
                            active.latency_ms = (ts - active.ts) / MS
                            active.matched_step = step
                            active.changed = changed
                            break
            elif active.latency_ms is None:
                if not floors:
                    # Keyed probe updates repaint a few dozen label pixels
                    # without input; a real step repaints its whole mask.
                    size = len(gray)
                    floors.update({step: max(16, changed_bytes(mask, size) // 100)
                                   for step, mask in masks.items()
                                   if mask.bit_length() <= size * 8})
                delta = int.from_bytes(gray, "little") ^ ref
                for step, mask in relevant:
                    if step not in floors:
                        continue
                    selected = delta & mask
                    changed = changed_bytes(selected, len(gray))
                    if changed >= floors[step]:
                        active.latency_ms = (ts - active.ts) / MS
                        active.matched_step = step
                        active.changed = changed
                        break
        previous = gray


PRESENCE = bytes([0] + [0xFF] * 255)


def presence(value, size):
    return int.from_bytes(value.to_bytes(size, "little").translate(PRESENCE), "little")


def training(samples, raw):
    timestamps = []
    live = lag = 0
    for ts, data in samples:
        size = len(data)
        raw.write(data)
        timestamps.append(ts)
        while lag + 1 < len(timestamps) and timestamps[lag + 1] <= ts - WINDOW:
            lag += 1
        if timestamps[lag] <= ts - WINDOW:
            earlier = os.pread(raw.fileno(), size, lag * size)
            live |= int.from_bytes(data, "little") ^ int.from_bytes(earlier, "little")
    return presence(live, size), timestamps


def replay(raw, timestamps, size):
    raw.seek(0)
    for ts in timestamps:
        yield ts, raw.read(size)


def driven(backend, rect, access, duration, period, cmds, masks, once=False, omit=None,
           build=None, crops=None, workload_off=False, allow_saturated=False):
    with phase(backend, rect, duration, access, build, workload_off,
               allow_saturated=allow_saturated) as (start, samples, evidence):
        plan = action_plan(cmds)
        with inputs(start, duration, period, plan, once, omit, backend in X11) as (stamps, lock):
            detect(samples, stamps, masks, lock, crops=crops)
    return stamps, evidence


def calibrate(backend, rect, access, cmds, mask_dir, report, build=None, workload_off=False):
    solo_period = 1570 * MS
    plan = action_plan(cmds)
    duration = len(plan) * solo_period + 100 * MS
    training_duration = XVFB_TRAINING if backend == "xvfb" else TRAINING
    with tempfile.TemporaryFile(dir=mask_dir, buffering=0) as raw:
        with phase(backend, rect, training_duration, access, build,
                   workload_off) as (start, samples, evidence):
            live, timestamps = training(samples, raw)
        shape = evidence["shape"]
        size = math.prod(shape)
        report["training"] = evidence
        stamps, evidence = driven(backend, rect, access, duration, solo_period, cmds,
                                  None, once=True, build=build, workload_off=workload_off)
        report["step_calibration"] = evidence
        if evidence["shape"] != shape or len(stamps) != len(plan):
            raise Unmeasured("step calibration incomplete")
        masks = {}
        for s in stamps:
            masks[s.step] = masks.get(s.step, 0) | presence(s.diff & ~live, size)
        # Drop the right-edge overlay scrollbar column, whose GTK fade
        # animates independently of the input step.
        w, h = shape
        edge = ((1 << ((w - 16) * 8)) - 1).to_bytes(w, "little")
        interior = int.from_bytes(edge * h, "little")
        masks = {step: mask & interior for step, mask in masks.items()}
        if backend in X11:
            # Keep the editor mask away from the GTK popover and scroll thumb.
            left, right = w // 4, w * 2 // 3
            row = ((1 << ((right - left) * 8)) - 1) << (left * 8)
            content = int.from_bytes(row.to_bytes(w, "little") * h, "little")
            for step in ("edit", "cancel", "retry-open"):
                masks[step] &= content
        report["mask_pixels"] = {step: changed_bytes(mask, size) for step, mask in masks.items()}
        masks = {step: mask for step, mask in masks.items() if report["mask_pixels"][step] >= 64}
        missing = [step for step in cmds if step not in masks]
        report["steps_excluded"] = missing
        if missing:
            raise Unmeasured(f"no detector for required controls: {', '.join(missing)}")
        crops = None
        if backend == "xvfb":
            crops = CropDetector(masks, shape, live, size, floor_mode=XVFB_FLOOR_MODE)
            report["crop_detector"] = crops.config()
        test = noise_stamps(start, 10 * NS, "*")
        detect(replay(raw, timestamps, size), test, masks, crops=crops)
        report["replay"] = noise_result(test)
        if any(s.latency_ms is not None for s in test):
            raise Unmeasured("step effect not separable from live content")
    return masks, shape, crops


def noise_result(test):
    return {"stamps": len(test), "lost": sum(s.latency_ms is None for s in test)}


def selftest(backend, rect, access, cmds, masks, report, build=None, crops=None, crop_dir=None,
             workload_off=False):
    plan = action_plan(cmds)
    if crops is not None:
        crops.reset_evidence()
        crops.save_dir = Path(crop_dir) if crop_dir else None
    gtk_dialog = backend not in X11 and build == "gtk"
    if gtk_dialog:
        inject(next(cmd for step, cmd in plan if step == "prefs-open"))
        time.sleep(2.0)
    with phase(backend, rect, 30 * NS, access, build, workload_off) as (start, samples, evidence):
        test = noise_stamps(start, 30 * NS, "*")
        detect(samples, test, masks, crops=crops)
    if gtk_dialog:
        inject(next(cmd for step, cmd in plan if step == "cancel"))
        time.sleep(1.5)
    report["noise"] = {**noise_result(test), **evidence,
                       "detections": [
                           {"step": s.matched_step, "changed": s.changed,
                            "stamp_ms": round((s.ts - start) / MS, 1),
                            "latency_ms": round(s.latency_ms, 1)}
                           for s in test if s.latency_ms is not None]}
    if crops is not None:
        report["noise"]["crops"] = crops.summary()
    if not test or any(s.latency_ms is not None for s in test):
        raise ControlFailure("noise control detected a step without input")

    period = 1570 * MS
    positive, evidence = driven(backend, rect, access, len(plan) * period + 100 * MS,
                                period, cmds, masks, once=True, build=build, crops=crops,
                                workload_off=workload_off)
    positive = [s for s in positive if s.step in masks]
    report["sensitivity"] = {**run_result(positive), **evidence}
    missing = [step for step in masks
               if not any(s.step == step and s.latency_ms is not None for s in positive)]
    if missing or not all(0 < (s.latency_ms or 0) < 1500 for s in positive):
        raise ControlFailure("sensitivity control missed an included step")

    if backend in X11:
        # The dialog Escape at the end of sensitivity restores a GTK focus
        # ring that fades after a few seconds; let it finish before the
        # omitted-step control.
        subprocess.run(["xdotool", "mousemove", "0", "0"], check=True, timeout=3)
        time.sleep(5.0)

    # Omit the first included step: no earlier input can still be animating
    # into its window, so a detection there can only come from the stream.
    omit = min(i for i, (step, _) in enumerate(plan) if step in masks)
    negative, evidence = driven(backend, rect, access, len(plan) * PERIOD + 100 * MS,
                                PERIOD, cmds, masks, once=True, omit=omit,
                                build=build, crops=crops, workload_off=workload_off)
    report["negative"] = {**run_result([s for s in negative if s.step in masks]), **evidence,
                          "omitted_step": plan[omit][0]}
    if len(negative) != len(plan) or not negative[omit].omitted or negative[omit].latency_ms is not None:
        raise ControlFailure("negative control detected the omitted step")


def run_result(stamps):
    lats = [s.latency_ms for s in stamps if s.latency_ms is not None]
    tools = [s.tool_ms for s in stamps if s.tool_ms is not None]
    return {
        "stamps": len(stamps), "measured": len(lats), "lost": len(stamps) - len(lats),
        "late": sum(lat > 50 for lat in lats), **stats(lats),
        "tool_p50_ms": percentile(tools, 0.50), "tool_p95_ms": percentile(tools, 0.95),
        "results": [dict(step=s.step, latency_ms=s.latency_ms, tool_ms=s.tool_ms,
                         lost=s.latency_ms is None) for s in stamps],
    }


def required_steps(backend):
    return X_STEPS if backend in X11 else WL_STEPS


def peer_viewport(root, build, shape, region):
    peer_path = root / ("gtk.json" if build == "candidate" else "candidate.json")
    if not peer_path.is_file():
        return
    peer = json.loads(peer_path.read_text())
    peer_shape = tuple(peer["shape"])
    peer_region = tuple(peer.get("region", ()))
    if peer_shape != tuple(shape) or peer_region != tuple(region):
        raise Unmeasured(
            f"viewports differ: {build} {tuple(region)} {tuple(shape)} != "
            f"peer {peer_region} {peer_shape}")


def intersection(root, build, required):
    own = json.loads((root / f"{build}.json").read_text())
    if not own.get("region"):
        raise Unmeasured(f"calibration viewport missing for {build}")
    missing = [step for step in required if step not in own["steps"]]
    if missing:
        raise Unmeasured(f"missing detectors for required controls: {', '.join(missing)}")
    peer_path = root / ("gtk.json" if build == "candidate" else "candidate.json")
    if peer_path.is_file():
        peer = json.loads(peer_path.read_text())
        peer_missing = [step for step in required if step not in peer["steps"]]
        if peer_missing:
            raise Unmeasured(f"peer build missing detectors for: {', '.join(peer_missing)}")
        if not peer.get("region"):
            raise Unmeasured("peer calibration viewport missing")
    peer_viewport(root, build, own["shape"], own["region"])
    return list(required), tuple(own["shape"])


def collect(mode, backend, build, app_id, title, dir_path, out, stats_file):
    root, output = Path(dir_path), Path(out)
    stats_path = Path(stats_file)
    workload_off = mode == "control" and os.environ.get("QUAL_WORKLOAD_OFF") == "1"
    report = {"backend": backend, "build": build}
    if workload_off:
        report["workload"] = "off"
    status = "pass"
    try:
        rect, wid = wait_window(backend, app_id, title, build)
        prime(backend)
        cmds = commands(backend, build, rect, wid)
        report["region"] = rect

        def verify_window(label):
            match = window(backend, app_id, title)
            current = match[0] if match and isinstance(match[0], tuple) else match
            if current != rect:
                raise Unmeasured(f"window moved or hidden before {build} {label}: {current} != {rect}")

        required = required_steps(backend)
        if mode == "control":
            masks, shape, crops = calibrate(backend, rect, stats_path, cmds, root, report, build=build,
                                            workload_off=workload_off)
            peer_viewport(root, build, shape, rect)
            if backend in X11:
                # Calibration leaves the first row expanded; collapse it before
                # the idle and sensitivity controls so every phase starts equal.
                inject(cmds["expand"][0])
                subprocess.run(["xdotool", "mousemove", "0", "0"], check=True, timeout=3)
                # GTK restores a focus ring after a dialog Escape and clears it
                # a few seconds later; let that settle before the idle control.
                time.sleep(5.0)
            verify_window("selftest")
            selftest(backend, rect, stats_path, cmds, masks, report, build=build,
                     crops=crops, crop_dir=output.parent / f"{output.stem}-crops",
                     workload_off=workload_off)
            for step, mask in masks.items():
                (root / f"{build}.{step}.mask").write_bytes(mask.to_bytes(math.prod(shape), "little"))
            if crops is not None:
                (root / f"{build}.live").write_bytes(
                    crops.live.to_bytes(math.prod(shape), "little"))
            dump(root / f"{build}.json",
                 {"steps": list(masks), "shape": shape, "region": rect})
        else:
            steps, shape = intersection(root, build, required)
            masks = {step: int.from_bytes((root / f"{build}.{step}.mask").read_bytes(), "little")
                     for step in steps}
            crops = None
            if backend == "xvfb":
                live = int.from_bytes((root / f"{build}.live").read_bytes(), "little")
                crops = CropDetector(masks, shape, live, math.prod(shape),
                                     floor_mode=XVFB_FLOOR_MODE)
            run = output.stem.removeprefix("run-")
            verify_window(f"run {run}")
            stamps, evidence = driven(backend, rect, stats_path, 60 * NS, PERIOD, cmds, masks,
                                      build=build, crops=crops, allow_saturated=True)
            report.update({"compared_steps": steps, **evidence})
            status = "saturated" if evidence["baseline_saturated"] else "pass"
            if evidence["shape"] != shape:
                raise Unmeasured("capture dimensions do not match calibration")
            compared = [s for s in stamps if s.step in masks]
            report.update(run_result(compared), stamps=len(stamps), compared_stamps=len(compared))
            observed = {s.step for s in compared}
            missing = [step for step in required if step not in observed]
            if missing:
                raise Unmeasured(f"run scored no action for required controls: {', '.join(missing)}")
            if len(compared) < 200:
                raise Unmeasured(f"fewer than 200 scored actions ({len(compared)})")
    except ControlFailure as err:
        report.update(status="fail", reason=str(err))
        return 1
    except (CaptureError, Unmeasured, OSError, ValueError, KeyError, subprocess.SubprocessError) as err:
        report.update(status="unmeasured", reason=str(err))
        if isinstance(err, Unmeasured) and err.evidence:
            report["failed_phase"] = err.evidence
        return 2
    else:
        report.update(status=status)
        if status == "saturated":
            print("SATURATED: baseline feed below its floors with a CPU-bound main thread; "
                  "reference only", file=sys.stderr)
        return 0
    finally:
        dump(output, report)
        if "reason" in report:
            print(f"{report['status'].upper()}: {report['reason']}", file=sys.stderr)


def build_results(runs):
    p95s = [r["p95_ms"] for r in runs if r["p95_ms"] is not None]
    tools = [s["tool_ms"] for r in runs for s in r["results"] if s["tool_ms"] is not None]
    posts = [percentile([s["latency_ms"] - s["tool_ms"] for s in r["results"] if s["latency_ms"] is not None and s["tool_ms"] is not None], 0.95) for r in runs]
    posts = [p for p in posts if p is not None]
    return {
        "runs": len(runs), "median_p95_ms": median(p95s) if p95s else None,
        "median_post_p95_ms": median(posts) if posts else None,
        "lost": sum(r["lost"] for r in runs), "late": sum(r["late"] for r in runs),
        "tool_p95_ms": percentile(tools, 0.95),
        "capture_interval": [r["capture_interval"] for r in runs],
        "load_lines_per_s": [r["load_lines_per_s"] for r in runs],
        "probe_updates_per_s": [r["probe_updates_per_s"] for r in runs],
        "main_cpu_pct_mean": [r["main_cpu_pct_mean"] for r in runs],
    }


def summarize(backend, dir_path, rc, reason, invocation="measure"):
    out = Path(dir_path)
    rc = int(rc)
    selftest_mode = invocation == "selftest"
    status = ("pass", "fail", "unmeasured", "unsupported")[rc]
    runs = {"candidate": [], "gtk": []}
    saturated = {"candidate": [], "gtk": []}
    controls = {}
    for build in runs:
        path = out / f"selftest-{build}.json"
        if path.is_file():
            controls[build] = json.loads(path.read_text())
    for i in range(1, 11):
        path = out / f"run-{i}.json"
        if path.is_file():
            run = json.loads(path.read_text())
            if run["status"] == "pass":
                runs[run["build"]].append(run)
            elif run["status"] == "saturated":
                saturated[run["build"]].append(run)
    candidate, gtk = (build_results(runs[build]) for build in runs)
    gating = backend in ("xwayland", "niri")
    baseline_saturated = bool(saturated["gtk"])
    verdict = {"backend": backend, "gating": gating, "clock": "injector_excluded",
               "absolute": None, "zero_lost": None, "relative": "unmeasured",
               "baseline_saturated": baseline_saturated,
               "baseline_main_cpu_pct_mean": None}
    if rc == 0 and runs["candidate"]:
        cand = candidate["median_post_p95_ms"]
        baseline = None if baseline_saturated else gtk["median_post_p95_ms"]
        absolute = cand is not None and cand <= 50
        zero_lost = candidate["lost"] == 0
        if cand is None or baseline is None:
            relative = "unmeasured"
        else:
            relative = "pass" if cand <= 0.8 * baseline else "fail"
        budget = "pass" if absolute and zero_lost and relative != "fail" else "fail"
        if gating and budget == "fail":
            rc, status = 1, "fail"
        elif gating and any(
            len(runs[build]) + len(saturated[build]) != 5
            or controls.get(build, {}).get("status") != "pass"
            or any(run["p95_ms"] is None for run in batch)
            for build, batch in runs.items()
        ):
            rc, status = 2, "unmeasured"
            budget = relative = "unmeasured"
            reason = "Hardware comparison requires passing controls and five measured runs per build (baseline runs may be saturated)"
        cpu = [r["main_cpu_pct_mean"] for r in saturated["gtk"]
               if r.get("main_cpu_pct_mean") is not None]
        verdict.update(absolute=absolute, zero_lost=zero_lost, relative=relative, budget=budget,
                       baseline_main_cpu_pct_mean=median(cpu) if cpu else None,
                       pre_injection_median_p95_ms={"candidate": candidate["median_p95_ms"],
                                                     "gtk": gtk["median_p95_ms"]})
    if rc == 0 and not runs["candidate"]:
        if selftest_mode:
            status = "selftest_pass"
        else:
            rc, status = 1, "fail"
            reason = reason or "no candidate measurement runs"
    batches = {build: runs[build] + saturated[build] for build in runs}
    compared = batches["candidate"][0]["compared_steps"] if all(batches.values()) else []
    dump(out / "results.json", {
        "backend": backend, "status": status, "candidate": candidate, "gtk": gtk,
        "gtk_saturated": build_results(saturated["gtk"]),
        "compared_steps": compared, "candidate_only_steps": (
            runs["candidate"][0]["compared_steps"] if runs["candidate"] and not compared else []),
        "steps_excluded": {b: r.get("steps_excluded", []) for b, r in controls.items()},
        "selftest": {b: r["status"] for b, r in controls.items()},
    })
    gate = status if gating or rc or status == "selftest_pass" else "recorded"
    dump(out / "verdict.json", {**verdict, "gate": gate, "reason": reason or None})
    print("G15-VERDICT " + json.dumps({
        "backend": backend, "absolute": verdict["absolute"], "zero_lost": verdict["zero_lost"],
        "relative": verdict["relative"], "budget": verdict.get("budget"),
        "baseline_saturated": verdict["baseline_saturated"],
        "baseline_main_cpu_pct_mean": verdict["baseline_main_cpu_pct_mean"],
        "gate": gate}, separators=(",", ":")))
    return rc


if __name__ == "__main__":
    mode, *args = sys.argv[1:]
    sys.exit(summarize(*args) if mode == "summarize" else collect(mode, *args))

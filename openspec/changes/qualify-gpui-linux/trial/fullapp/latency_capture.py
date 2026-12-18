"""Find a visible window and yield complete gray frames on the monotonic clock."""

import json
import math
import os
import re
import subprocess
import sys
import time


class CaptureError(Exception):
    pass


class UnsupportedRung(CaptureError):
    pass


def capture_env(backend):
    if backend != "xwayland":
        return None
    return dict(os.environ, WAYLAND_DISPLAY=os.environ["QUAL_CAPTURE_WAYLAND_DISPLAY"])


def check_globals(backend):
    info = subprocess.check_output(["wayland-info"], env=capture_env(backend),
                                   text=True, timeout=5)
    globals_ = set(re.findall(r"interface: '([^']+)'", info))
    if not globals_:
        raise CaptureError("wayland-info did not list any globals")
    screencopy = "zwlr_screencopy_manager_v1"
    if screencopy not in globals_ and not {
        "ext_output_image_capture_source_manager_v1", "ext_image_copy_capture_manager_v1"
    } <= globals_:
        raise UnsupportedRung(screencopy)
    keyboard = "zwp_virtual_keyboard_manager_v1"
    if backend != "xwayland" and keyboard not in globals_:
        raise UnsupportedRung(keyboard)


def ipc(*cmd, env=None):
    return json.loads(subprocess.check_output(cmd, env=env, timeout=3))


def sway_windows(node):
    if (node.get("app_id") or node.get("shell") or node.get("window_properties")) and node.get("visible", True):
        yield node
    for child in node.get("nodes", []) + node.get("floating_nodes", []):
        yield from sway_windows(child)


def select_window(windows, app_id, title):
    visible = [w for w in windows if w.get("visible", True) and not
               (w.get("hidden") or w.get("is_hidden"))]
    exact = next((w for w in visible if w.get("app_id") == app_id), None)
    if exact is not None:
        return exact
    return next(
        (w for w in visible if not w.get("app_id") and title.casefold() in
         (w.get("title") or w.get("name") or "").casefold()), None)


def x11_window(app_id, title):
    for key, value in (("--class", app_id), ("--name", title)):
        result = subprocess.run(["xdotool", "search", "--limit", "1", "--onlyvisible",
                                 key, re.escape(value)], capture_output=True, text=True, timeout=3)
        if result.returncode == 0 and result.stdout.strip():
            return result.stdout.strip()
    return None


def window(backend, app_id, title):
    wid = None
    if backend in ("xvfb", "xwayland"):
        wid = x11_window(app_id, title)
        if not wid:
            return None
    if backend == "xvfb":
        geo = dict(line.split("=", 1) for line in subprocess.check_output(
            ["xdotool", "getwindowgeometry", "--shell", wid], text=True,
            timeout=3).splitlines())
        width, height = map(int, subprocess.check_output(
            ["xdotool", "getdisplaygeometry"], text=True, timeout=3).split())
        x, y, w, h = (int(geo[key]) for key in ("X", "Y", "WIDTH", "HEIGHT"))
        rect = clipped(x, y, w, h, 0, 0, width, height)
    elif backend in ("sway", "xwayland"):
        env = capture_env(backend)
        try:
            windows = ipc("swaymsg", "-t", "get_windows", "--raw", env=env)
        except subprocess.CalledProcessError:
            # Sway 1.12 exposes the same rectangles through get_tree.
            windows = sway_windows(ipc("swaymsg", "-t", "get_tree", "--raw", env=env))
        win = select_window(windows, app_id, title)
        if not win:
            return None
        rect = tuple(win["rect"][key] for key in ("x", "y", "width", "height"))
    else:
        win = select_window(ipc("niri", "msg", "--json", "windows"), app_id, title)
        if not win:
            return None
        workspaces = ipc("niri", "msg", "--json", "workspaces")
        workspace = next((ws for ws in workspaces if ws["id"] == win["workspace_id"]), None)
        if not workspace or not workspace["is_active"]:
            return None
        outputs = ipc("niri", "msg", "--json", "outputs")
        output = outputs[workspace["output"]]["logical"]
        ox, oy, ow, oh = (output[key] for key in ("x", "y", "width", "height"))
        layout = win["layout"]
        pos = layout.get("tile_pos_in_workspace_view")
        dx, dy = layout.get("window_offset_in_tile") or (0, 0)
        ww, wh = layout["window_size"]
        if pos is not None:
            rect = clipped(ox + pos[0] + dx, oy + pos[1] + dy, ww, wh, ox, oy, ow, oh)
        elif win.get("is_floating"):
            rect = clipped(ox + (ow - ww) / 2, oy + (oh - wh) / 2, ww, wh, ox, oy, ow, oh)
        else:
            rect = clipped(ox, oy, min(ww, ow), min(wh, oh), ox, oy, ow, oh)
        wid = win["id"]
    if min(rect[2:]) <= 0:
        return None
    return rect, wid


def focus(backend, app_id, wid):
    if backend in ("xvfb", "xwayland"):
        subprocess.run(["xdotool", "windowfocus", "--sync", str(wid)], check=True, timeout=3)
    elif backend == "sway":
        subprocess.run(["swaymsg", f'[app_id="{app_id}"] focus'], check=True, timeout=3)
    else:
        subprocess.run(["niri", "msg", "action", "focus-window", "--id", str(wid)],
                       check=True, timeout=3)


def niri_focused(wid, deadline):
    """Poll until the compositor reports the window focused or the deadline passes."""
    while time.monotonic() < deadline:
        windows = ipc("niri", "msg", "--json", "windows")
        win = next((w for w in windows if w["id"] == wid), None)
        if win and win.get("is_focused"):
            return True
        time.sleep(0.25)
    return False


def clipped(x, y, w, h, ox, oy, ow, oh):
    left, top = max(ox, math.ceil(x)), max(oy, math.ceil(y))
    return left, top, min(ox + ow, math.floor(x + w)) - left, min(
        oy + oh, math.floor(y + h)) - top


def wait_window(backend, app_id, title, build=None):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if backend == "niri":
            win = select_window(ipc("niri", "msg", "--json", "windows"), app_id, title)
            if win:
                wid = win["id"]
                focus(backend, app_id, wid)
                if not win.get("is_floating"):
                    subprocess.run(
                        ["niri", "msg", "action", "toggle-window-floating", "--id", str(wid)],
                        check=False, timeout=3,
                    )
                    # Let the tile become a floating window before sizing it.
                    time.sleep(0.2)
                # Pin the window to the capture budget so every step repaints inside the region.
                for action, size in (("set-window-width", 1280), ("set-window-height", 698)):
                    subprocess.run(
                        ["niri", "msg", "action", action, "--id", str(wid), str(size)],
                        check=False, timeout=3,
                    )
                # Keys reach the app only while the compositor reports its
                # surface focused, and a live desktop can take focus back.
                if not niri_focused(wid, deadline):
                    raise CaptureError(f"window {wid} never became focused")
                time.sleep(0.7)
                match = window(backend, app_id, title)
                if match:
                    return match
            time.sleep(0.25)
            continue
        match = window(backend, app_id, title)
        if match:
            rect, wid = match
            focus(backend, app_id, wid)
            if backend == "sway" and build == "gtk":
                # Pin the window to the capture budget. The preferences dialog
                # never exceeds its parent window, so its repaint stays inside
                # the region instead of falling outside a top-left crop.
                for command in ("resize setwidth 1280", "resize setheight 698"):
                    subprocess.run(["swaymsg", f'[app_id="{app_id}"] {command}'],
                                   check=False, timeout=3)
            # Let compositor placement/opening animations settle before fixing the region.
            time.sleep(0.7)
            match = window(backend, app_id, title)
            if match:
                return match
        time.sleep(0.25)
    raise CaptureError(f"no visible window for {app_id} or {title}")


def frames(backend, rect):
    x, y, w, h = rect
    if backend == "xvfb":
        src = f"{os.environ.get('DISPLAY', ':99').split('.')[0]}.0+{x},{y}"
        cmd = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-use_wallclock_as_timestamps",
               "1", "-copyts", "-f", "x11grab", "-framerate", "120", "-video_size",
               f"{w}x{h}", "-i", src, "-vf", "format=gray", "-f", "rawvideo",
               "-pix_fmt", "gray", "-fps_mode", "passthrough", "-flush_packets", "1", "pipe:1"]
        with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
            try:
                while data := proc.stdout.read(w * h):
                    ts = time.monotonic_ns()
                    if len(data) != w * h:
                        break
                    yield ts, (w, h), data
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        proc.kill()
        raise CaptureError("ffmpeg frame stream ended")
    cmd = ["grim", "-g", f"{x},{y} {w}x{h}", "-t", "ppm", "-"]
    env = capture_env(backend)
    while True:
        ppm = subprocess.check_output(cmd, env=env, timeout=3)
        ts = time.monotonic_ns()
        magic, dims, depth, pixels = ppm.split(b"\n", 3)
        width, height = map(int, dims.split())
        if magic != b"P6" or depth != b"255" or len(pixels) != 3 * width * height:
            raise CaptureError("grim did not return a complete 8-bit PPM frame")
        yield ts, (width, height), pixels[1::3]


if __name__ == "__main__":
    try:
        check_globals(sys.argv[1])
    except UnsupportedRung as err:
        print(f"UNSUPPORTED-RUNG: {err}", file=sys.stderr)
        sys.exit(3)
    except (CaptureError, OSError, subprocess.SubprocessError) as err:
        print(f"UNMEASURED: {err}", file=sys.stderr)
        sys.exit(2)

"""Find a visible window and yield complete gray frames on the monotonic clock."""

import json
import math
import os
import re
import subprocess
import sys
import time


VIEWPORT = (1280, 698)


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
    exact = next(
        (w for w in visible if w.get("app_id") == app_id or
         (w.get("window_properties") or {}).get("class") == app_id), None)
    if exact is not None or not title:
        return exact
    return next(
        (w for w in visible if not w.get("app_id") and title.casefold() in
         (w.get("title") or w.get("name") or
          (w.get("window_properties") or {}).get("title") or "").casefold()), None)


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
        tree = ipc("swaymsg", "-t", "get_tree", "--raw", env=env)
        win = select_window(sway_windows(tree), app_id, title)
        if not win:
            return None
        rect = tuple(win["rect"][key] for key in ("x", "y", "width", "height"))
        if backend == "sway":
            wid = win.get("id")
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


def sway_command(command):
    try:
        result = subprocess.run(["swaymsg", command], capture_output=True, text=True, timeout=3)
    except (OSError, subprocess.TimeoutExpired) as err:
        raise CaptureError(f"sway window resize failed: {err}") from err
    if result.returncode != 0:
        raise CaptureError(
            f"sway window resize failed: {result.stderr.strip() or result.stdout.strip()}"
        )
    try:
        replies = json.loads(result.stdout)
    except ValueError as err:
        raise CaptureError(f"sway window resize reply invalid: {err}") from err
    if not isinstance(replies, list) or not replies or any(
        not isinstance(reply, dict) or not reply.get("success") for reply in replies
    ):
        raise CaptureError(f"sway window resize rejected: {result.stdout.strip()}")


def sway_pinned(backend, app_id, title):
    """Report the rect once it holds the shared viewport for a settled window."""
    target = (0, 0) + VIEWPORT
    held = 0
    for _ in range(12):
        time.sleep(0.25)
        match = window(backend, app_id, title)
        held = held + 1 if match and tuple(match[0]) == target else 0
        if held == 8:
            return True
    return False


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


def niri_viewport(win):
    if os.environ.get("QUAL_NIRI_NESTED") != "1":
        return VIEWPORT
    workspaces = ipc("niri", "msg", "--json", "workspaces")
    workspace = next((ws for ws in workspaces if ws["id"] == win["workspace_id"]), None)
    if workspace is None:
        raise CaptureError(f"niri workspace {win['workspace_id']} is missing")
    outputs = ipc("niri", "msg", "--json", "outputs")
    output = outputs.get(workspace["output"], {}).get("logical")
    if not output:
        raise CaptureError(f"niri output {workspace['output']} has no logical size")
    return int(output["width"]), int(output["height"])


def outer_target(rect):
    """Map a nested niri rect onto the outer sway surface that shows it.

    A capture on the nested compositor waits for niri to service a new client,
    and that wait reaches 140 ms while the app renders on the GPU. The outer
    sway serves the same pixels from its own output without that wait.
    """
    runtime = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    current = os.environ.get("WAYLAND_DISPLAY")
    try:
        names = sorted(name for name in os.listdir(runtime)
                       if re.fullmatch(r"wayland-\d+", name) and name != current)
    except OSError as err:
        raise CaptureError(f"outer sway socket unreadable: {err}") from err
    if len(names) != 1:
        raise CaptureError(f"outer sway socket not unique: {names}")
    tree = ipc("swaymsg", "-t", "get_tree", "--raw")
    surfaces = [win["rect"] for win in sway_windows(tree)
                if win.get("rect", {}).get("width") and win["rect"].get("height")]
    if not surfaces:
        raise CaptureError("outer sway shows no surface for the nested compositor")
    surface = max(surfaces, key=lambda rect_: rect_["width"] * rect_["height"])
    x, y, w, h = rect
    outputs = ipc("niri", "msg", "--json", "outputs")
    logical = [out["logical"] for out in outputs.values() if out.get("logical")]
    origin = next((out for out in logical
                   if out["x"] <= x < out["x"] + out["width"]
                   and out["y"] <= y < out["y"] + out["height"]), None)
    if origin is None:
        raise CaptureError(f"no niri output holds {rect}")
    mapped = clipped(surface["x"] + x - origin["x"], surface["y"] + y - origin["y"], w, h,
                     surface["x"], surface["y"], surface["width"], surface["height"])
    if min(mapped[2:]) <= 0:
        raise CaptureError(f"nested rect {rect} is outside the outer surface {surface}")
    return dict(os.environ, WAYLAND_DISPLAY=names[0]), mapped


def capture_command(backend, rect):
    env = capture_env(backend)
    if backend == "niri" and os.environ.get("QUAL_NIRI_NESTED") == "1":
        env, rect = outer_target(rect)
    x, y, w, h = rect
    return ["grim", "-g", f"{x},{y} {w}x{h}", "-t", "ppm", "-"], env


def warm_niri_capture(rect, deadline_s=15.0):
    """Pull frames until the capture source serves steady 60 Hz captures."""
    cmd, env = capture_command("niri", rect)
    deadline = time.monotonic() + deadline_s
    previous = None
    steady = 0
    while time.monotonic() < deadline and steady < 5:
        try:
            subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                           env=env, check=True, timeout=3)
        except (OSError, subprocess.SubprocessError):
            break
        now = time.monotonic()
        steady = steady + 1 if previous is not None and now - previous <= 0.04 else 0
        previous = now


def wait_window(backend, app_id, title, build=None):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if backend == "niri":
            win = select_window(ipc("niri", "msg", "--json", "windows"), app_id, title)
            if win:
                wid = win["id"]
                focus(backend, app_id, wid)
                viewport = niri_viewport(win)
                try:
                    if not win.get("is_floating"):
                        subprocess.run(
                            ["niri", "msg", "action", "toggle-window-floating", "--id", str(wid)],
                            check=True, timeout=3,
                        )
                        # Let the tile become a floating window before sizing it.
                        time.sleep(0.2)
                    if os.environ.get("QUAL_NIRI_NESTED") == "1":
                        subprocess.run(
                            ["niri", "msg", "action", "move-floating-window",
                             "--id", str(wid), "--x", "0", "--y", "0"],
                            check=True, timeout=3,
                        )
                    # Pin the window to the shared viewport so every step repaints inside the region.
                    for action, size in (("set-window-width", viewport[0]),
                                         ("set-window-height", viewport[1])):
                        subprocess.run(
                            ["niri", "msg", "action", action, "--id", str(wid), str(size)],
                            check=True, timeout=3,
                        )
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as err:
                    raise CaptureError(f"niri window resize failed: {err}") from err
                # Keys reach the app only while the compositor reports its
                # surface focused, and a live desktop can take focus back.
                if not niri_focused(wid, deadline):
                    raise CaptureError(f"window {wid} never became focused")
                time.sleep(0.7)
                match = window(backend, app_id, title)
                if match:
                    rect = match[0]
                    expected = niri_viewport(win)
                    if rect[0] < 0 or rect[1] < 0 or any(
                        abs(size - exp) > 4
                        for size, exp in zip(rect[2:], expected)
                    ):
                        raise CaptureError(
                            f"niri window viewport {rect} != {expected}"
                        )
                    warm_niri_capture(rect)
                    return match
            time.sleep(0.25)
            continue
        match = window(backend, app_id, title)
        if match:
            rect, wid = match
            focus(backend, app_id, wid)
            if backend == "xvfb":
                try:
                    subprocess.run(
                        ["xdotool", "windowmove", "--sync", str(wid), "0", "0"],
                        check=True, timeout=3,
                    )
                    subprocess.run(
                        ["xdotool", "windowsize", "--sync", str(wid),
                         str(VIEWPORT[0]), str(VIEWPORT[1])],
                        check=True, timeout=3,
                    )
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as err:
                    raise CaptureError(f"xvfb window resize failed: {err}") from err
            elif backend == "sway":
                # Pin both builds to the shared viewport. The preferences dialog
                # never exceeds its parent window, so its repaint stays inside
                # the region instead of falling outside a top-left crop.
                # The default normal border adds its width and title bar to the
                # container rect, so only a borderless container has a rect
                # equal to the requested size.
                for command in (f"[con_id={wid}] border none",
                                f"[con_id={wid}] floating enable"):
                    sway_command(command)
                    # The float transition arranges on the next transaction,
                    # and a resize sent before it is dropped.
                    time.sleep(0.4)
                for _ in range(4):
                    sway_command(f"[con_id={wid}] resize set width {VIEWPORT[0]} px "
                                 f"height {VIEWPORT[1]} px")
                    # A window that outgrew the output keeps part of its area
                    # outside it, where the capture region cannot follow.
                    sway_command(f"[con_id={wid}] move absolute position 0 0")
                    # GTK re-asserts its own client size within a second of a
                    # resize, so the first right rect is not yet the final one.
                    if sway_pinned(backend, app_id, title):
                        break
            # Let compositor placement/opening animations settle before fixing the region.
            time.sleep(0.7)
            match = window(backend, app_id, title)
            if match:
                if backend == "sway" and tuple(match[0]) != (0, 0) + VIEWPORT:
                    raise CaptureError(
                        f"sway window viewport {match[0]} != {(0, 0) + VIEWPORT}"
                    )
                if backend == "xvfb" and tuple(match[0][2:]) != VIEWPORT:
                    raise CaptureError(f"xvfb window viewport {match[0]} != {VIEWPORT}")
                return match
        time.sleep(0.25)
    raise CaptureError(f"no visible window for {app_id} or {title}")


def frames(backend, rect):
    x, y, w, h = rect
    if backend == "xvfb":
        src = f"{os.environ.get('DISPLAY', ':99').split('.')[0]}.0+{x},{y}"
        cmd = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-use_wallclock_as_timestamps",
               "1", "-copyts", "-f", "x11grab", "-framerate", "120", "-video_size",
               f"{w}x{h}", "-draw_mouse", "0", "-i", src, "-vf", "format=gray", "-f", "rawvideo",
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
    cmd, env = capture_command(backend, rect)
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

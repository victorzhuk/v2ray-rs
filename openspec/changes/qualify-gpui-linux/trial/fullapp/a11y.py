#!/usr/bin/env python3
"""Accessibility gate (G7): AT-SPI tree dump, Orca speech, AT-SPI-only actions.

Runs inside BOUNDED under a private session bus. Two modes:

    a11y.py                standalone: inspect an already-started app
    a11y.py --spawn        start the app itself with the lib.sh conventions
                           (private XDG tree via fixture.sh, --profile
                           development, APP_BIN, /work/out/a11y artifacts)

--spawn also dumps the GTK 0.22.1 baseline tree when GTK_BIN exists. Without a
session bus or display, --spawn re-execs itself under dbus-run-session and
starts Xvfb. Each spawn keeps DBUS_SESSION_BUS_ADDRESS in the app environment
and flips org.a11y.Status.IsEnabled to true once per launch, so accesskit_unix
registers its AT-SPI adapter on the same bus pyatspi reads. Artifacts:
a11y-result.json, app-tree.json/txt, app-tree-preferences.json/txt,
gtk-tree.json/txt, focus-order.json, orca logs and dialog frames.
"""

import argparse
import glob
import json
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import time

WORK = pathlib.Path(os.environ.get("QUAL_WORK", "/work"))
HERE = pathlib.Path(__file__).resolve().parent
TITLE = os.environ.get("QUAL_APP_TITLE", "V2Ray Manager")

checks = []


def check(name, ok, detail=""):
    ok = bool(ok)
    checks.append({"name": name, "ok": ok, "detail": str(detail)})
    tag = "PASS" if ok else "FAIL"
    line = f"{tag}: {name}" + (f" ({detail})" if detail else "")
    print(f"[a11y] {line}", flush=True)
    return ok


def ensure_session():
    if os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        return
    if "--spawn" not in sys.argv:
        sys.exit("a11y: no DBUS_SESSION_BUS_ADDRESS and not running under a session bus")
    os.execvp("dbus-run-session", ["dbus-run-session", "--", sys.executable,
                                   os.path.abspath(__file__), *sys.argv[1:]])


def ensure_display():
    if os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"):
        return None
    proc = subprocess.Popen(
        ["Xvfb", ":99", "-screen", "0", "1280x800x24", "-nolisten", "tcp"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    lock = pathlib.Path("/tmp/.X99-lock")
    for _ in range(20):
        if lock.exists():
            break
        time.sleep(0.25)
    else:
        proc.terminate()
        sys.exit("a11y: Xvfb did not start")
    os.environ["DISPLAY"] = ":99"
    return proc


def seed_case(name, language):
    case = WORK / "run" / "a11y" / name
    home = case / "home"
    for sub in ("config", "data", "cache"):
        (home / sub).mkdir(parents=True, exist_ok=True)
    (case / "state").mkdir(parents=True, exist_ok=True)
    runtime = case / "runtime"
    if runtime.exists():
        shutil.rmtree(runtime)
    runtime.mkdir(parents=True, exist_ok=True)
    runtime.chmod(0o700)
    parent_runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if parent_runtime and parent_runtime != str(runtime):
        for pattern in ("wayland-*", "sway-ipc.*.sock", "niri.wayland-*.sock"):
            for sock in glob.glob(os.path.join(parent_runtime, pattern)):
                try:
                    if not stat.S_ISSOCK(os.stat(sock).st_mode):
                        continue
                except OSError:
                    continue
                link = runtime / pathlib.Path(sock).name
                if not link.exists() and not link.is_symlink():
                    link.symlink_to(sock)
    env = os.environ.copy()
    env.update(
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / "config"),
        XDG_DATA_HOME=str(home / "data"),
        XDG_CACHE_HOME=str(home / "cache"),
        XDG_STATE_HOME=str(case / "state"),
        XDG_RUNTIME_DIR=str(runtime),
    )
    fixture = pathlib.Path(os.environ.get("QUAL_FIXTURE", str(HERE / "fixture.sh")))
    subprocess.run([sys.executable, str(fixture), "--home", str(home),
                    "--language", language], check=True, timeout=60)
    return env


def enable_a11y():
    """Set org.a11y.Status.IsEnabled=true so accesskit_unix registers its
    AT-SPI adapter. accesskit_unix waits for that switch before it joins the
    bus; a missing org.a11y.Bus only means no screen reader support on this
    rung, so the failure is suppressed, never fatal."""
    try:
        subprocess.run(
            ["gdbus", "call", "--session", "--dest", "org.a11y.Bus",
             "--object-path", "/org/a11y/bus", "--method",
             "org.freedesktop.DBus.Properties.Set", "org.a11y.Status",
             "IsEnabled", "<true>"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=10, check=False)
    except (OSError, subprocess.SubprocessError) as exc:
        print(f"[a11y] enable org.a11y.Status failed: {exc!r}", flush=True)


def spawn_app(binary, env, log_path):
    log = open(log_path, "wb")
    proc = subprocess.Popen([binary, "--profile", "development"], env=env,
                            stdout=log, stderr=subprocess.STDOUT)
    pathlib.Path(OUT / "app.pid").write_text(f"{proc.pid}\n")
    # Once per spawn: let the app's event loop start, flip the bus switch,
    # then give AT-SPI time to see the adapter before any tree polling.
    time.sleep(0.3)
    enable_a11y()
    time.sleep(0.5)
    return proc


def stop_proc(proc):
    if proc is None or proc.poll() is not None:
        return
    proc.terminate()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait(timeout=5)


# --- AT-SPI -------------------------------------------------------------------

STATE_FILTER = ["ACTIVE", "CHECKED", "EDITABLE", "ENABLED", "EXPANDED", "FOCUSED",
                "FOCUSABLE", "MODAL", "MULTI_LINE", "PRESSED", "READ_ONLY",
                "RESIZABLE", "SELECTABLE", "SELECTED", "SHOWING", "SINGLE_LINE",
                "VISIBLE"]

MAX_NODES = 8000
MAX_DEPTH = 25


def state_names(node):
    try:
        st = node.getState()
    except Exception:
        return []
    out = []
    for s in STATE_FILTER:
        const = getattr(pyatspi, f"STATE_{s}", None)
        if const is None:
            continue
        try:
            if st.contains(const):
                out.append(s)
        except Exception:
            pass
    return out


def actions_of(node):
    try:
        act = node.queryAction()
    except Exception:
        return []
    names = []
    for i in range(act.nActions):
        for m in ("getName", "getActionName"):
            try:
                names.append(str(getattr(act, m)(i)))
                break
            except Exception:
                continue
    return names


def text_of(node):
    try:
        t = node.queryText()
        count = t.characterCount
    except Exception:
        return None
    if count <= 0:
        return ""
    try:
        return t.getText(0, min(count, 400))
    except Exception:
        return None


def walk(node, records, depth=0, path="0"):
    if depth > MAX_DEPTH or len(records) >= MAX_NODES:
        return
    try:
        role = node.getRoleName()
        name = node.name or ""
    except Exception:
        return
    rec = {"path": path, "role": role, "name": name, "states": state_names(node)}
    acts = actions_of(node)
    if acts:
        rec["actions"] = acts
    states = rec["states"]
    if "EDITABLE" in states or role in ("text", "text field", "paragraph", "entry"):
        t = text_of(node)
        if t is not None:
            rec["text"] = t
    records.append((path, rec, node))
    try:
        count = node.childCount
    except Exception:
        return
    for i in range(min(count, 200)):
        try:
            child = node.getChildAtIndex(i)
        except Exception:
            continue
        if child is None:
            continue
        walk(child, records, depth + 1, f"{path}.{i}")


def find_app(title, timeout):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            desktop = pyatspi.Registry.getDesktop(0)
            for i in range(desktop.childCount):
                try:
                    app = desktop.getChildAtIndex(i)
                except Exception:
                    continue
                if app is None:
                    continue
                records = []
                walk(app, records)
                for path, rec, _node in records:
                    if rec["role"] == "frame" and title in rec["name"]:
                        return app, records
        except Exception as exc:
            print(f"[a11y] tree poll: {exc}", flush=True)
        time.sleep(0.5)
    return None, None


def write_tree(records, stem):
    (OUT / f"{stem}.json").write_text(
        json.dumps([r for _p, r, _n in records], ensure_ascii=False, indent=1),
        encoding="utf-8")
    lines = []
    for path, rec, _n in records:
        indent = "  " * path.count(".")
        line = f"{path} {indent}{rec['role']} '{rec['name']}' [{','.join(rec['states'])}]"
        if rec.get("actions"):
            line += f" ({','.join(rec['actions'])})"
        if "text" in rec:
            line += f" text={rec['text']!r}"
        lines.append(line)
    (OUT / f"{stem}.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")


def write_focus_order(records, stem="focus-order"):
    current = [{"path": p, "role": r["role"], "name": r["name"]}
               for p, r, _ in records if "FOCUSED" in r["states"]]
    order = [{"path": p, "role": r["role"], "name": r["name"]}
             for p, r, _ in records if "FOCUSABLE" in r["states"]]
    (OUT / f"{stem}.json").write_text(
        json.dumps({"current_focused": current, "focusable_order": order},
                   ensure_ascii=False, indent=1), encoding="utf-8")
    return current


# --- frames -------------------------------------------------------------------

def capture_frame(name):
    OUT.joinpath("frames").mkdir(parents=True, exist_ok=True)
    path = OUT / "frames" / f"{name}.png"
    outer_wayland = os.environ.get("QUAL_CAPTURE_WAYLAND_DISPLAY")
    if (os.environ.get("DISPLAY") and shutil.which("import")
            and not outer_wayland):
        subprocess.run(["import", "-window", "root", "-silent", str(path)],
                       check=False, timeout=15)
    elif shutil.which("grim"):
        env = os.environ.copy()
        if outer_wayland:
            env["WAYLAND_DISPLAY"] = outer_wayland
        subprocess.run(["grim", str(path)], env=env, check=False, timeout=15)
    else:
        return None
    if not path.is_file() or path.stat().st_size == 0:
        return None
    colors = subprocess.run(
        ["identify", "-quiet", "-format", "%k", str(path)],
        capture_output=True, text=True, timeout=15).stdout.strip()
    try:
        if int(colors or 0) <= 4:
            return None
    except ValueError:
        return None
    return path


def pixel_delta(a, b):
    res = subprocess.run(["compare", "-metric", "AE", str(a), str(b), "null:"],
                         capture_output=True, text=True, timeout=30)
    raw = (res.stderr or "").strip().split()[0] if (res.stderr or "").strip() else "0"
    raw = raw.split(".")[0]
    try:
        return int(raw)
    except ValueError:
        return 0


# --- window focus ---------------------------------------------------------------

def focus_window(title):
    """Give the app window keyboard focus via xdotool. Xvfb runs no window
    manager, so no frame ever reports ACTIVE and no control reports FOCUSED
    unless something sets the X input focus directly."""
    if not (os.environ.get("DISPLAY") and shutil.which("xdotool")):
        return False
    try:
        res = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", title],
                             capture_output=True, text=True, timeout=10)
        ids = res.stdout.split()
        if not ids:
            return False
        subprocess.run(["xdotool", "windowfocus", ids[0]],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=10, check=False)
        return True
    except (OSError, subprocess.SubprocessError):
        return False


def xdotool_key(key):
    """Send a key to whatever holds the X input focus; pyatspi keyboard
    synthesis does not reach the GPUI focus chain under Xvfb."""
    if not (os.environ.get("DISPLAY") and shutil.which("xdotool")):
        return
    try:
        subprocess.run(["xdotool", "key", key], stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=10, check=False)
    except (OSError, subprocess.SubprocessError):
        pass


# --- Orca ---------------------------------------------------------------------

def orca_log_text():
    paths = [OUT / "orca-stdout.log"]
    for pattern in (str(OUT / "debug-*.log"), str(OUT / "debug-*.out"),
                    str(OUT / "orca" / "debug-*.log"),
                    str(OUT / "orca" / "debug-*.out"),
                    os.path.join(os.path.expanduser("~"), "debug-*.log")):
        paths.extend(pathlib.Path(p) for p in glob.glob(pattern))
    chunks = []
    for p in paths:
        try:
            if p.is_file():
                chunks.append(p.read_text(errors="replace"))
        except OSError:
            pass
    return "\n".join(chunks)


def orca_phase(focused_now):
    log_path = OUT / "orca-stdout.log"
    version = subprocess.run(["orca", "--version"], capture_output=True, text=True,
                             timeout=10)
    (OUT / "orca-version.txt").write_text(
        (version.stdout + version.stderr).strip() + "\n")
    with open(log_path, "wb") as log:
        proc = subprocess.Popen(["orca", "--replace", "--debug"], cwd=OUT,
                                stdout=log, stderr=subprocess.STDOUT,
                                env=os.environ.copy())
    time.sleep(4)
    if proc.poll() is not None:
        check("orca started", False, f"exited with {proc.returncode}")
        return

    announced = []
    records = []
    focus_window(TITLE)
    app, _ = find_app(TITLE, 10)
    if app is not None:
        def focused_names():
            fresh = []
            walk(app, fresh)
            return [r["name"] for _fp, r, _fn in fresh if "FOCUSED" in r["states"]]

        walk(app, records)
        focusables = [(p, r, n) for p, r, n in records
                      if "FOCUSABLE" in r["states"] and "SHOWING" in r["states"]]
        # window frame first, then the first focusable controls
        targets = [x for x in records if x[1]["role"] == "frame"][:1] + focusables[:5]
        for _p, _rec, node in targets:
            try:
                node.queryComponent().grabFocus()
            except Exception:
                pass
            time.sleep(0.6)
            cur = focused_names()
            if not cur:
                xdotool_key("Tab")
                time.sleep(0.6)
                cur = focused_names()
            announced.extend(n for n in cur if n and n not in announced)
    time.sleep(2)
    stop_proc(proc)

    text = orca_log_text()
    (OUT / "orca-speech-log.txt").write_text(text, encoding="utf-8")
    check("orca produced a log", len(text.strip()) > 0,
          f"{len(text)} bytes")
    speech_lines = [ln for ln in text.splitlines() if "speech output" in ln.lower()]
    (OUT / "orca-speech-lines.txt").write_text("\n".join(speech_lines) + "\n",
                                               encoding="utf-8")
    check("orca speaks the window title", TITLE in text,
          f"title={TITLE!r}, {len(speech_lines)} speech lines")
    missing = [n for n in announced if n not in text]
    check("orca speaks each focused control name",
          bool(announced) and not missing,
          f"focused={announced!r} missing={missing!r}")
    focused_now.extend(announced)


# --- preferences via doAction ---------------------------------------------------

PREFS_NAMES = ("Preferences", "Параметры")
OPEN_DELTA_MIN = 10000
TREE_GROWTH_MIN = 20


def preferences_phase(app, records):
    before = capture_frame("prefs-before")
    count0 = len(records)
    target = None
    for path, rec, node in records:
        if rec["name"] in PREFS_NAMES and rec.get("actions") \
                and "SHOWING" in rec["states"]:
            target = (path, rec, node)
            break
    if target is None:
        check("preferences control present with actions", False,
              f"none of {PREFS_NAMES} exposes an action")
        return
    path, rec, node = target
    try:
        act = node.queryAction()
    except Exception:
        act = None
    if act is None:
        check("preferences dialog opens via AT-SPI doAction", False,
              f"{path} '{rec['name']}' exposes no Action interface")
        return
    idx = 0
    for i in range(act.nActions):
        for m in ("getName", "getActionName"):
            try:
                if str(getattr(act, m)(i)).lower() in ("press", "click", "activate"):
                    idx = i
                    break
            except Exception:
                continue
    detail = f"action={idx} on {path} '{rec['name']}'"
    try:
        act.doAction(idx)
    except Exception as exc:
        check("preferences dialog opens via AT-SPI doAction", False,
              f"{detail}: {exc!r}")
        return
    time.sleep(1.5)
    after = capture_frame("prefs-after")
    opened = False
    frame_detail = "frame missing"
    if before and after:
        delta = pixel_delta(before, after)
        opened = delta >= OPEN_DELTA_MIN
        frame_detail = f"delta={delta}"
    fresh = []
    walk(app, fresh)
    write_tree(fresh, "app-tree-preferences")
    check("preferences dialog opens via AT-SPI doAction", opened, frame_detail)
    names = {r["name"] for _p, r, _n in fresh}
    has_editable = any("EDITABLE" in r["states"] for _p, r, _n in fresh)
    check("preferences exposes accessible content",
          len(fresh) >= TREE_GROWTH_MIN and {"Preferences", "Close"} <= names
          and has_editable,
          f"nodes {count0} -> {len(fresh)}")


def main():
    global OUT, pyatspi
    ap = argparse.ArgumentParser()
    ap.add_argument("--spawn", action="store_true", help="start the app itself")
    ap.add_argument("--language", default=os.environ.get("FIXTURE_LANGUAGE", "english"),
                    choices=["english", "russian"])
    ap.add_argument("--out", default=os.environ.get("QUAL_OUT_DIR", str(WORK / "out" / "a11y")))
    ap.add_argument("--app-bin", default=os.environ.get("APP_BIN",
                    "/work/bin/candidate/v2ray-rs"))
    ap.add_argument("--gtk-bin", default=os.environ.get("GTK_BIN",
                    "/work/bin/gtk-0.22.1/v2ray-rs"))
    ap.add_argument("--window-wait", type=int,
                    default=int(os.environ.get("QUAL_WINDOW_WAIT", "30")))
    args = ap.parse_args()

    OUT = pathlib.Path(args.out)
    OUT.mkdir(parents=True, exist_ok=True)
    OUT.joinpath("frames").mkdir(exist_ok=True)
    title = TITLE

    app_proc = gtk_proc = xvfb = None
    try:
        if args.spawn:
            ensure_session()
        xvfb = ensure_display()

        try:
            import pyatspi  # noqa: PLC0415 (needs the bus/display settled first)
        except ImportError:
            print("a11y: python atspi bindings missing (install python-atspi)",
                  file=sys.stderr)
            return 2

        if args.spawn:
            env = seed_case("candidate", args.language)
            app_proc = spawn_app(args.app_bin, env, OUT / "app-a11y.log")

        app, records = find_app(title, args.window_wait)
        if app is None:
            check("app visible in AT-SPI tree", False, f"title={title!r}")
            return finish()
        check("app visible in AT-SPI tree", True, f"{len(records)} nodes")

        focus_window(title)
        records = []
        walk(app, records)

        frames = [r for _p, r, _n in records if r["role"] == "frame"]
        check("window title present", any(title in r["name"] for r in frames),
              f"{[r['name'] for r in frames]!r}")

        write_tree(records, "app-tree")
        current = write_focus_order(records)
        check("focus order recorded", len(current) >= 0 and
              any("FOCUSABLE" in r["states"] for _p, r, _n in records),
              f"focused={[c['name'] for c in current]!r}")

        orca_phase([])

        enable_a11y()
        time.sleep(0.5)
        app, records = find_app(title, 10)
        if app is None:
            check("preferences control present with actions", False,
                  "app tree unavailable after orca exited")
        else:
            focus_window(title)
            records = []
            walk(app, records)
            preferences_phase(app, records)

        if args.spawn:
            stop_proc(app_proc)
            app_proc = None
            gtk_path = pathlib.Path(args.gtk_bin)
            if gtk_path.is_file():
                env = seed_case("gtk", args.language)
                gtk_proc = spawn_app(str(gtk_path), env, OUT / "app-gtk.log")
                gapp, grecords = find_app(title, args.window_wait)
                if gapp is None:
                    check("gtk tree dumped", False, "frame not found")
                else:
                    write_tree(grecords, "gtk-tree")
                    write_focus_order(grecords, "gtk-focus-order")
                    check("gtk tree dumped", True, f"{len(grecords)} nodes")
            else:
                check("gtk tree dumped", True, f"GTK_BIN absent: {args.gtk_bin}")
    finally:
        stop_proc(app_proc)
        stop_proc(gtk_proc)
        if xvfb is not None:
            stop_proc(xvfb)
    return finish()


def finish():
    failures = sum(1 for c in checks if not c["ok"])
    (OUT / "a11y-result.json").write_text(
        json.dumps({"gate": "G7", "checks": checks, "failures": failures},
                   ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"[a11y] DONE: G7 {'all checks passed' if failures == 0 else f'{failures} failing checks'}",
          flush=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())

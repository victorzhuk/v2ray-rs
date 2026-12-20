#!/usr/bin/env bash
# G10 (portal cancel) and G11 (theme) gates.
# G10: startup with a working private xdg-desktop-portal (GTK backend) sets the
#      baseline; a fake org.freedesktop.portal.Settings that answers Cancelled
#      must not slow startup past baseline + 2 s, must not open a dialog, and
#      the theme must still resolve through the local fallback chain.
# G11: fixture appearance light/dark/system produce three distinct frames and
#      system follows the fake portal color-scheme (dark -> dark colors while
#      the header keeps its Palette icon).
# Usage: portal-theme.sh [portal|theme|all] [xvfb|xwayland|niri|sway]
#      (default: all xvfb)
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

scenario=${1:-all}
backend=${2:-xvfb}
case $scenario in
portal | theme | all) ;;
*)
    echo "usage: portal-theme.sh [portal|theme|all] [xvfb|xwayland|niri|sway]" >&2
    exit 2
    ;;
esac
case $backend in
xvfb | xwayland | niri | sway) ;;
*)
    echo "usage: portal-theme.sh [portal|theme|all] [xvfb|xwayland|niri|sway]" >&2
    exit 2
    ;;
esac
run_portal=0
run_theme=0
case $scenario in
portal) run_portal=1 ;;
theme) run_theme=1 ;;
all) run_portal=1 run_theme=1 ;;
esac
qual_setup_gate portal
qual_out_suffix "$backend"
qual_log SETUP "backend=$backend scenario=$scenario app=$QUAL_APP_BIN"

qual_backend_start "$backend" || exit 1
trap 'cleanup_case; qual_backend_stop' EXIT

# qual_env_xdg unsets the session bus address; dbus-run-session owns the bus we
# still need for the portal, tray and gdbus calls. Restore it after each case.
QUAL_SESSION_ADDR=${DBUS_SESSION_BUS_ADDRESS:-}
qual_case_xdg() {
    qual_env_xdg "$1"
    [[ -n $QUAL_SESSION_ADDR ]] && export DBUS_SESSION_BUS_ADDRESS=$QUAL_SESSION_ADDR
    return 0
}

cleanup_case() {
    qual_stop_app
    portal_stop_all
}

# Native Wayland rungs need xdg_wm_base; a compositor without it is an
# unsupported rung, not a failing one.
if ! qual_backend_is_x11; then
    listing=$(wayland-info 2>/dev/null || true)
    printf '%s\n' "$listing" >"$QUAL_OUT/wayland-info.txt"
    if ! grep -q xdg_wm_base <<<"$listing"; then
        qual_log UNSUPPORTED "$QUAL_GATE: xdg_wm_base not advertised; see wayland-info.txt"
        printf '%s\n' "UNSUPPORTED-RUNG: xdg_wm_base" >>"$QUAL_HARNESS_LOG"
        echo "UNSUPPORTED-RUNG: xdg_wm_base" >&2
        exit 3
    fi
fi

write_results_json() {
    [[ -f $QUAL_OUT/results.kv ]] || : >"$QUAL_OUT/results.kv"
    python3 - "$QUAL_OUT/results.kv" "$QUAL_OUT/results.json" <<'PY_JSON'
import json
import sys

out = {}
for line in open(sys.argv[1]):
    line = line.rstrip("\n")
    if line and not line.startswith("#"):
        key, _, value = line.partition("=")
        out[key] = value
with open(sys.argv[2], "w") as fh:
    fh.write(json.dumps(out, indent=1, sort_keys=True) + "\n")
PY_JSON
}

# --- frame comparison helpers (not in lib.sh; local to this gate) -------------

AE_SAME_MAX=6000 # <= ~0.6% of 1280x800: same rendering, tolerates a blinking caret
AE_DIFF_MIN=150  # > this: visibly different frames

frame_ae() {
    qual_compare_ae "$1" "$2" || echo 999999999
}

frame_sig() { identify -quiet -format '%#' "$1" 2>/dev/null; }

first_frame_ms() { # $1 = spawn time in ns; echoes ms to first nonblank frame
    local t0=$1 waited=0 ts
    while ((waited < QUAL_WINDOW_WAIT * 10)); do
        if qual_capture_frame probe && qual_frame_nonblank "$QUAL_OUT/frames/probe.png"; then
            ts=$(date +%s%N)
            echo $(((ts - t0) / 1000000))
            return 0
        fi
        sleep 0.15
        waited=$((waited + 1))
    done
    return 1
}

send_key() { # send_key <keysym> [modifier]
    local key=$1 mod=${2:-}
    if qual_backend_is_x11; then
        [[ -n $mod ]] && key="$mod+$key"
        xdotool key "$key" 2>/dev/null
    elif [[ -n $mod ]]; then
        wtype -M "$mod" -s 100 -k "$key" -s 100 -m "$mod" 2>/dev/null
    else
        wtype -s 150 -k "$key" 2>/dev/null
    fi
}

emit_result() { printf '%s\n' "$1" >>"$QUAL_OUT/results.kv"; }

# --- fake org.freedesktop.portal.Settings -------------------------------------

write_fake_portal() {
    cat >"$QUAL_RUN/fake_portal.py" <<'PY_PORTAL'
"""Fake org.freedesktop.portal.Settings on the private session bus.

Modes:
  scheme  serve org.freedesktop.appearance color-scheme from a mutable value;
          stdin lines: "scheme 0|1|2" (also emits SettingChanged), "exit"
  cancel  every Settings call raises org.freedesktop.portal.Error.Cancelled
"""
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

MODE = sys.argv[1]
IFACE = "org.freedesktop.portal.Settings"

DBusGMainLoop(set_as_default=True)
loop = GLib.MainLoop()
bus = dbus.SessionBus()
scheme = {"value": dbus.UInt32(0)}


def say(msg):
    print(f"fake-portal: {msg}", flush=True)


class Cancelled(dbus.exceptions.DBusException):
    _dbus_error_name = "org.freedesktop.portal.Error.Cancelled"


class FakeSettings(dbus.service.Object):
    def __init__(self):
        self.name_desktop = dbus.service.BusName("org.freedesktop.portal.Desktop", bus)
        self.name_settings = dbus.service.BusName("org.freedesktop.portal.Settings", bus)
        super().__init__(bus, "/org/freedesktop/portal/desktop")

    def appearance(self):
        return {
            "color-scheme": scheme["value"],
            "contrast": dbus.UInt32(0),
        }

    @dbus.service.method(IFACE, in_signature="ss", out_signature="v")
    def Read(self, namespace, key):
        if MODE == "cancel":
            raise Cancelled("Cancelled")
        if namespace == "org.freedesktop.appearance" and key == "color-scheme":
            return scheme["value"]
        raise Cancelled("Cancelled")

    @dbus.service.method(IFACE, in_signature="as", out_signature="a{sa{sv}}")
    def ReadAll(self, namespaces):
        if MODE == "cancel":
            raise Cancelled("Cancelled")
        out = {}
        for namespace in namespaces:
            if namespace == "org.freedesktop.appearance":
                out[namespace] = self.appearance()
        return out

    @dbus.service.signal(IFACE, signature="ssv")
    def SettingChanged(self, namespace, key, value):
        pass


obj = FakeSettings()
say(f"mode={MODE}")
say(f"color-scheme -> {int(scheme['value'])}")


def on_stdin(fd, _cond, _obj):
    line = fd.readline().strip()
    if line == "exit":
        loop.quit()
        return False
    if line.startswith("scheme "):
        value = dbus.UInt32(int(line.split()[1]))
        scheme["value"] = value
        obj.SettingChanged("org.freedesktop.appearance", "color-scheme", value)
        say(f"color-scheme -> {int(value)}")
    return True


GLib.io_add_watch(sys.stdin, GLib.IO_IN, on_stdin, obj)
loop.run()
PY_PORTAL
}

wait_portal_name() {
    local waited=0 reply
    while ((waited < 20)); do
        reply=$(gdbus call --session --dest org.freedesktop.DBus \
            --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.NameHasOwner \
            org.freedesktop.portal.Settings 2>/dev/null) || reply=
        if [[ $reply == *true* ]]; then
            return 0
        fi
        sleep 0.5
        waited=$((waited + 1))
    done
    return 1
}

PORTAL_PIDS=()
FAKE_PORTAL_PID=
FAKE_PORTAL_CTL=
FAKE_PORTAL_CTL_FD=
portal_stop_all() {
    local p
    if [[ -n ${FAKE_PORTAL_CTL_FD:-} ]]; then
        eval "exec ${FAKE_PORTAL_CTL_FD}>&-" 2>/dev/null || true
        FAKE_PORTAL_CTL_FD=
    fi
    for p in "${PORTAL_PIDS[@]}"; do
        kill -TERM "$p" 2>/dev/null || true
    done
    if [[ -n ${FAKE_PORTAL_PID:-} ]]; then
        kill -TERM "$FAKE_PORTAL_PID" 2>/dev/null || true
    fi
    for p in "${PORTAL_PIDS[@]}"; do
        wait "$p" 2>/dev/null || true
    done
    if [[ -n ${FAKE_PORTAL_PID:-} ]]; then
        wait "$FAKE_PORTAL_PID" 2>/dev/null || true
    fi
    PORTAL_PIDS=()
    FAKE_PORTAL_PID=
    rm -f "${FAKE_PORTAL_CTL:-}" 2>/dev/null || true
    FAKE_PORTAL_CTL=
    # comm only 15 chars, so -x never matches the portal names; -f does
    pkill -f '(^|/)xdg-desktop-portal(-gtk)?( |$)' 2>/dev/null || true
}

start_real_portal() {
    local portal
    for portal in /usr/lib/xdg-desktop-portal /usr/libexec/xdg-desktop-portal; do
        [[ -x $portal ]] && break
        portal=
    done
    if [[ -z $portal ]]; then
        qual_log WARN "xdg-desktop-portal binary not found in /usr/lib or /usr/libexec"
        return 1
    fi
    mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal"
    printf '[preferred]\ndefault=gtk\n' >"$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
    "$portal" >>"$QUAL_OUT/real-portal.log" 2>&1 &
    PORTAL_PIDS+=($!)
    wait_portal_name || {
        qual_log WARN "started $portal but it never owned org.freedesktop.portal.Settings"
        return 1
    }
}

start_fake_portal() { # start_fake_portal <scheme|cancel>
    local mode=$1 script=$QUAL_RUN/fake_portal.py ctl=$QUAL_RUN/fake-portal.ctl
    write_fake_portal
    python3 -m py_compile "$script" || {
        qual_fail "fake_portal.py does not compile"
        return 1
    }
    # stdin on a FIFO we hold open: a closed stdin must not end the control loop
    portal_stop_all
    rm -f "$ctl"
    mkfifo "$ctl" || return 1
    exec {FAKE_PORTAL_CTL_FD}<> "$ctl"
    FAKE_PORTAL_CTL=$ctl
    : >"$QUAL_OUT/fake-portal.log"
    python3 "$script" "$mode" <"$ctl" >>"$QUAL_OUT/fake-portal.log" 2>&1 &
    FAKE_PORTAL_PID=$!
    wait_portal_name || {
        qual_fail "fake portal Settings name never appeared"
        return 1
    }
}

# fake_portal_ctl <command>: scheme 0|1|2 | exit
fake_portal_ctl() {
    if [[ -z ${FAKE_PORTAL_CTL:-} ]]; then
        qual_fail "fake portal control pipe missing"
        return 1
    fi
    printf '%s\n' "$1" >"$FAKE_PORTAL_CTL"
    if [[ $1 == scheme\ * ]]; then
        local want=${1#scheme } waited=0
        while ((waited < 100)); do
            if grep -Fq "fake-portal: color-scheme -> $want" \
                "$QUAL_OUT/fake-portal.log" 2>/dev/null; then
                return 0
            fi
            sleep 0.05
            waited=$((waited + 1))
        done
        qual_fail "fake portal did not apply scheme $want"
        return 1
    fi
}

# one startup case: launch the app, time to first frame, capture its frame
# sets T_MS and FRAME on success
startup_case() { # startup_case <case> <frame-name>
    local case=$1 frame=$2 t0
    rm -f "$QUAL_OUT/app-$QUAL_GATE.log"
    t0=$(date +%s%N)
    qual_start_app
    T_MS=$(first_frame_ms "$t0") || {
        qual_fail "$case: no first frame within ${QUAL_WINDOW_WAIT}s"
        return 1
    }
    sleep 3
    qual_capture_frame "$frame" || {
        qual_fail "$case: frame capture failed"
        return 1
    }
    FRAME=$QUAL_OUT/frames/$frame.png
    return 0
}

# --- G10: portal cancel --------------------------------------------------------

if ((run_portal)); then
    qual_case_xdg portal-baseline
    qual_fixture --language english
    BASELINE_MODE=real-portal
    if start_real_portal; then
        qual_log SETUP "baseline portal: real xdg-desktop-portal (gtk backend)"
    else
        qual_log WARN "real xdg-desktop-portal unavailable; baseline falls back to the fake scheme portal"
        BASELINE_MODE=fake-portal
        portal_stop_all
        start_fake_portal scheme || exit 1
        fake_portal_ctl "scheme 0"
    fi
    startup_case portal-baseline baseline-light || exit 1
    T0_MS=$T_MS
    qual_check "$(( $(qual_window_count) == 1 ? 0 : 1 ))" \
        "baseline: exactly one window (count=$(qual_window_count))"
    qual_check_log_clean || qual_fail "baseline rejected the fixture"
    qual_stop_app
    portal_stop_all
    qual_log DONE "baseline startup ${T0_MS}ms ($BASELINE_MODE)"
    emit_result baseline_mode=$BASELINE_MODE
    emit_result baseline_startup_ms=$T0_MS

    # cancel: Settings answers Cancelled on every call
    qual_case_xdg portal-cancel
    qual_fixture --language english
    start_fake_portal cancel || exit 1
    startup_case portal-cancel cancel-light || exit 1
    T1_MS=$T_MS
    qual_check "$((T1_MS <= T0_MS + 2000 ? 0 : 1))" \
        "cancel startup ${T1_MS}ms within baseline ${T0_MS}ms + 2s"
    qual_check "$(( $(qual_window_count) == 1 ? 0 : 1 ))" \
        "cancel: exactly one window, no dialog (count=$(qual_window_count))"
    qual_check "$(qual_app_alive && echo 0 || echo 1)" "cancel: app still alive after startup"
    ae=$(frame_ae "$FRAME" "$QUAL_OUT/frames/baseline-light.png")
    qual_check "$((ae <= AE_SAME_MAX ? 0 : 1))" \
        "cancel: theme falls back to light like the working portal (ae=$ae)"
    qual_stop_app
    portal_stop_all
    emit_result cancel_startup_ms=$T1_MS

    # reference: working fake portal with color-scheme=1 (dark)
    qual_case_xdg portal-dark
    qual_fixture --language english
    start_fake_portal scheme || exit 1
    fake_portal_ctl "scheme 1"
    startup_case portal-dark portal-dark || exit 1
    qual_check "$(( $(qual_window_count) == 1 ? 0 : 1 ))" \
        "portal-dark: exactly one window (count=$(qual_window_count))"
    qual_stop_app
    portal_stop_all

    # cancel + gtk-3.0 settings.ini dark: the local fallback must resolve dark
    qual_case_xdg portal-cancel-dark
    qual_fixture --language english
    mkdir -p "$XDG_CONFIG_HOME/gtk-3.0"
    printf '[Settings]\ngtk-application-prefer-dark-theme=true\n' \
        >"$XDG_CONFIG_HOME/gtk-3.0/settings.ini"
    start_fake_portal cancel || exit 1
    startup_case portal-cancel-dark cancel-ini-dark || exit 1
    qual_stop_app
    portal_stop_all

    ae=$(frame_ae "$QUAL_OUT/frames/portal-dark.png" "$QUAL_OUT/frames/baseline-light.png")
    qual_check "$((ae > AE_DIFF_MIN ? 0 : 1))" \
        "portal color-scheme=1 actually renders dark (ae=$ae)"
    ae=$(frame_ae "$QUAL_OUT/frames/cancel-ini-dark.png" "$QUAL_OUT/frames/portal-dark.png")
    qual_check "$((ae <= AE_SAME_MAX ? 0 : 1))" \
        "cancel: ini fallback resolves the same dark theme (ae=$ae)"
    emit_result cancel_ini_dark_ae_vs_portal_dark=$ae

    write_results_json
fi

# --- G11: theme fixtures against the fake color-scheme -------------------------

if ((run_theme)); then
    qual_setup_gate theme
    qual_out_suffix "$backend"
    run_theme_case() { # run_theme_case <appearance> [scheme]
        local appearance=$1 scheme=${2:-0}
        local frame=theme-$appearance
        qual_case_xdg "theme-$appearance"
        qual_fixture --language english --appearance "$appearance"
        start_fake_portal scheme || return 1
        fake_portal_ctl "scheme $scheme"
        startup_case "theme-$appearance" "$frame" || {
            qual_stop_app
            portal_stop_all
            return 1
        }
        qual_stop_app
        portal_stop_all
    }

    run_theme_case light 0 || true
    run_theme_case dark 0 || true
    run_theme_case system 1 || true

    L=$QUAL_OUT/frames/theme-light.png
    D=$QUAL_OUT/frames/theme-dark.png
    S=$QUAL_OUT/frames/theme-system.png
    ae_ld=$(frame_ae "$L" "$D")
    ae_ls=$(frame_ae "$L" "$S")
    ae_ds=$(frame_ae "$D" "$S")
    emit_result "frame_sig_light=$(frame_sig "$L")"
    emit_result "frame_sig_dark=$(frame_sig "$D")"
    emit_result "frame_sig_system=$(frame_sig "$S")"
    emit_result ae_light_dark=$ae_ld
    emit_result ae_light_system=$ae_ls
    emit_result ae_dark_system=$ae_ds

    qual_check "$((ae_ld > AE_DIFF_MIN ? 0 : 1))" "light and dark frames differ (ae=$ae_ld)"
    qual_check "$((ae_ls > AE_DIFF_MIN ? 0 : 1))" "light and system frames differ (ae=$ae_ls)"
    qual_check "$((ae_ds > AE_DIFF_MIN ? 0 : 1))" "dark and system frames differ (ae=$ae_ds)"

    # system follows the fake color-scheme: scheme=1 resolves the dark theme while
    # the header keeps its Palette icon, so system sits close to dark, far from light
    ae=$(frame_ae "$S" "$D")
    qual_check "$((ae <= AE_SAME_MAX ? 0 : 1))" \
        "system follows fake color-scheme=1 into the dark theme (ae vs dark=$ae)"
    ae=$(frame_ae "$S" "$L")
    qual_check "$((ae > AE_DIFF_MIN ? 0 : 1))" \
        "system with dark scheme is not light (ae vs light=$ae)"

    # observation only (the gate demands startup following; live re-apply needs the
    # app to subscribe to portal SettingChanged): flip the scheme while system runs
    qual_case_xdg theme-system-live
    qual_fixture --language english --appearance system
    if start_fake_portal scheme; then
        fake_portal_ctl "scheme 1"
        qual_start_app
        if qual_wait_window; then
            sleep 1
            qual_capture_frame theme-live-dark
            fake_portal_ctl "scheme 2"
            sleep 5
            qual_capture_frame theme-live-light
            ae=$(frame_ae "$QUAL_OUT/frames/theme-live-dark.png" "$QUAL_OUT/frames/theme-live-light.png")
            if ((ae > AE_DIFF_MIN)); then
                qual_log OBSERVE "live color-scheme flip re-renders (ae=$ae)"
            else
                qual_log OBSERVE "live color-scheme flip did not re-render (ae=$ae); startup path only"
            fi
            emit_result live_flip_ae=$ae
        else
            qual_fail "theme-system-live: no window"
        fi
        qual_stop_app
        portal_stop_all
    fi

    write_results_json
fi

qual_summary
rc=$?
qual_log DONE "frames and logs in $QUAL_WORK/out/portal-$backend and $QUAL_WORK/out/theme-$backend"
exit $rc

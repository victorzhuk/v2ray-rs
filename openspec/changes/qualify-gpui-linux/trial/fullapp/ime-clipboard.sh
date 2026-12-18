#!/usr/bin/env bash
# IME and clipboard gates (G8, G9): fcitx5 pinyin preedit and commit into the
# node filter input, then clipboard paste and copy round-trips.
# Backends: xvfb/xwayland (XIM, XMODIFIERS=@im=fcitx) and sway/niri
# (text-input-v3). A native Wayland rung without zwp_text_input_v3 or
# zwp_input_method_v2 prints UNSUPPORTED-RUNG and exits 3.
# Usage: ime-clipboard.sh [ime|clipboard|all] [xvfb|xwayland|niri|sway]
# Run inside BOUNDED under a session bus; artifacts in /work/out/ime-<backend>/
# and /work/out/clipboard-<backend>/. The field is read through the AT-SPI text
# interface.
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

scenario=${1:-all}
backend=${2:-xvfb}
case $scenario in
ime | clipboard | all) ;;
*)
    echo "usage: ime-clipboard.sh [ime|clipboard|all] [xvfb|xwayland|niri|sway]" >&2
    exit 2
    ;;
esac
case $backend in
xvfb | xwayland | niri | sway) ;;
*)
    echo "usage: ime-clipboard.sh [ime|clipboard|all] [xvfb|xwayland|niri|sway]" >&2
    exit 2
    ;;
esac
run_ime=0
run_clip=0
case $scenario in
ime) run_ime=1 ;;
clipboard) run_clip=1 ;;
all) run_ime=1 run_clip=1 ;;
esac
qual_setup_gate ime
qual_out_suffix "$backend"
qual_log SETUP "backend=$backend scenario=$scenario app=$QUAL_APP_BIN"

# On the Wayland rung keep the captured bus address: without X11 there is no
# autolaunch alignment, so every child must point at the same explicit bus.
QUAL_BUS_ADDR=${DBUS_SESSION_BUS_ADDRESS:-}
export QUAL_USE_VK=1
qual_backend_start "$backend" || exit 1
if ! qual_backend_is_x11; then
    unset DISPLAY
    [[ -n $QUAL_BUS_ADDR ]] && export DBUS_SESSION_BUS_ADDRESS=$QUAL_BUS_ADDR
fi
trap 'qual_stop_app; ime_stop_fcitx; ime_stop_clip_owners; qual_backend_stop' EXIT

IME_SRC='qual-source-42'
CLIP_SENTINEL='clipboard-sentinel-7f3a'
PREEDIT_DELTA_MIN=150     # preedit text inside the 220 px filter box

ime_stop_fcitx() {
    pkill -TERM -x fcitx5 2>/dev/null || true
    sleep 0.3
    pkill -KILL -x fcitx5 2>/dev/null || true
}

ime_stop_clip_owners() {
    pkill -TERM -x xclip 2>/dev/null || true
    pkill -TERM -x wl-copy 2>/dev/null || true
}

# Native Wayland IME needs the compositor text-input and input-method globals;
# a compositor without them is an unsupported rung, not a failing one.
if ((run_ime)) && ! qual_backend_is_x11; then
    listing=$(wayland-info 2>/dev/null || true)
    printf '%s\n' "$listing" >"$QUAL_OUT/wayland-info.txt"
    missing=
    grep -qE 'zwp_text_input(_manager)?_v3' <<<"$listing" || missing=zwp_text_input_v3
    if [[ -z $missing ]] && ! grep -qE 'zwp_input_method(_manager)?_v2' <<<"$listing"; then
        missing=zwp_input_method_v2
    fi
    if [[ -n $missing ]]; then
        qual_log UNSUPPORTED "$QUAL_GATE: $missing not advertised; see wayland-info.txt"
        printf '%s\n' "UNSUPPORTED-RUNG: $missing" >>"$QUAL_HARNESS_LOG"
        echo "UNSUPPORTED-RUNG: $missing" >&2
        exit 3
    fi
fi

# qual_key <spec>: spec uses '+' for modifiers, e.g. ctrl+space, BackSpace.
qual_key() {
    local spec=$1
    if qual_backend_is_x11; then
        xdotool key --clearmodifiers "$spec"
    elif [[ -n ${QUAL_KEY_FD:-} ]]; then
        qual_vk_key_spec "$spec"
    else
        local -a args=(-s 150) rel=()
        local k=$spec part
        while [[ $k == *+* ]]; do
            part=${k%%+*}
            k=${k#*+}
            args+=(-M "$part" -s 100)
            rel+=(-m "$part")
        done
        args+=(-k "$k" -s 100 "${rel[@]}")
        wtype "${args[@]}"
    fi
}

# qual_type <text>: plain keystrokes into the focused window.
qual_type() {
    if qual_backend_is_x11; then
        xdotool type --clearmodifiers --delay 60 "$1"
    elif [[ -n ${QUAL_KEY_FD:-} ]]; then
        qual_vk_type "$1"
    else
        wtype -s 150 "$1"
    fi
}

ime_write_fcitx_profile() {
    local dir=$XDG_CONFIG_HOME/fcitx5
    mkdir -p "$dir"
    cat >"$dir/profile" <<'EOF'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=pinyin

[Groups/0/Items/0]
Name=keyboard-us
Layout=us

[Groups/0/Items/1]
Name=pinyin

[GroupOrder]
0=Default
EOF
}

ime_start_fcitx() {
    if qual_backend_is_x11; then
        export XMODIFIERS=@im=fcitx GTK_IM_MODULE=fcitx QT_IM_MODULE=fcitx
    else
        unset XMODIFIERS GTK_IM_MODULE QT_IM_MODULE
    fi
    fcitx5 >>"$QUAL_OUT/fcitx5.log" 2>&1 &
    local pid=$! i names
    for i in $(seq 1 40); do
        kill -0 "$pid" 2>/dev/null || return 1
        names=$(gdbus call --session --dest org.freedesktop.DBus \
            --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.ListNames 2>/dev/null || true)
        if [[ $names == *org.fcitx.Fcitx5* ]] &&
            fcitx5-remote >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.25
    done
    return 1
}

ime_activate_pinyin() {
    local cur i
    cur=$(fcitx5-remote -n 2>/dev/null || echo '')
    if [[ $cur == *pinyin* ]]; then
        return 0
    fi
    for i in 1 2 3; do
        qual_key ctrl+space || return 1
        sleep 0.6
        cur=$(fcitx5-remote -n 2>/dev/null || echo '')
        [[ $cur == *pinyin* ]] && return 0
    done
    return 1
}

# clip_write/clip_read: xclip on X11 (forks and holds the selection), wl-copy
# and wl-paste on Wayland.
clip_write() {
    if qual_backend_is_x11; then
        printf '%s' "$1" | xclip -selection clipboard -i
    else
        printf '%s' "$1" | wl-copy
    fi
}

clip_read() {
    if qual_backend_is_x11; then
        xclip -selection clipboard -o 2>/dev/null
        return 0
    fi
    local mime out
    for mime in 'text/plain;charset=utf-8' UTF8_STRING text/plain; do
        if out=$(wl-paste --no-newline --type "$mime" 2>/dev/null); then
            printf '%s' "$out"
            return 0
        fi
    done
    return 1
}

# Write the AT-SPI text probe (reads only; never injects input).
HELPER=$QUAL_RUN/atspi_text.py
cat >"$HELPER" <<'PYEOF'
#!/usr/bin/env python3
"""Read the focused editable text field of the app through AT-SPI."""
import json
import os
import sys
import time

import pyatspi

TITLE = os.environ.get("QUAL_APP_TITLE", "V2Ray Manager")
WAIT = float(os.environ.get("HELPER_WAIT", "10"))
MODE = sys.argv[1] if len(sys.argv) > 1 else "read"


def states_of(node):
    out = []
    st = node.getState()
    for s in ("EDITABLE", "SHOWING", "FOCUSED", "SINGLE_LINE", "MULTI_LINE"):
        const = getattr(pyatspi, f"STATE_{s}", None)
        if const is not None and st.contains(const):
            out.append(s)
    return out


def text_of(node):
    try:
        t = node.queryText()
        n = t.characterCount
        return t.getText(0, max(n, 0)) if n > 0 else ""
    except Exception:
        return None


def editable_nodes():
    desktop = pyatspi.Registry.getDesktop(0)
    hits = []

    def walk(node, depth):
        if depth > 25 or len(hits) > 50:
            return
        try:
            role = node.getRoleName()
            name = node.name or ""
            states = states_of(node)
        except Exception:
            return
        if "EDITABLE" in states and "SHOWING" in states and \
                role in ("text", "text field", "entry", "paragraph"):
            hits.append((role, name, states, node))
        try:
            count = node.childCount
        except Exception:
            return
        for i in range(min(count, 200)):
            try:
                child = node.getChildAtIndex(i)
            except Exception:
                continue
            if child is not None:
                walk(child, depth + 1)

    deadline = time.time() + WAIT
    while time.time() < deadline and not hits:
        for i in range(desktop.childCount):
            try:
                app = desktop.getChildAtIndex(i)
            except Exception:
                continue
            if app is None:
                continue
            try:
                walk(app, 0)
            except Exception:
                pass
            if hits:
                break
        if not hits:
            time.sleep(0.5)
    return hits


def emit(payload):
    print(json.dumps(payload, ensure_ascii=False))


def main():
    hits = editable_nodes()
    if not hits:
        emit({"ok": False, "found": 0})
        return
    role, name, states, node = hits[0]
    payload = {"ok": True, "found": len(hits), "role": role, "name": name,
               "states": states}
    if MODE == "focus":
        try:
            node.queryComponent().grabFocus()
        except Exception as exc:
            payload["grab_error"] = repr(exc)
        time.sleep(0.4)
        try:
            payload["states"] = states_of(node)
        except Exception:
            pass
    payload["focused"] = "FOCUSED" in payload["states"]
    payload["text"] = text_of(node)
    emit(payload)


main()
PYEOF

ime_read_field() {
    local out tag=$1
    out=$(HELPER_WAIT=6 python3 "$HELPER" read 2>"$QUAL_RUN/helper.err") || true
    printf '%s\n' "$out" >"$QUAL_RUN/$tag.json"
    printf '%s' "$out"
}

ime_field_text() {
    local json=$1
    printf '%s' "$json" | jq -r '.text // ""' 2>/dev/null
}

ime_focus_field() {
    local out tag=$1 try
    out=$(HELPER_WAIT=10 python3 "$HELPER" focus 2>"$QUAL_RUN/helper.err") || true
    printf '%s\n' "$out" >"$QUAL_RUN/$tag.json"
    if printf '%s' "$out" | jq -e '.ok and .focused' >/dev/null 2>&1; then
        return 0
    fi
    for try in $(seq 1 12); do
        qual_key Tab || return 1
        sleep 0.4
        out=$(ime_read_field "field-tab-$try")
        if printf '%s' "$out" | jq -e '.ok and .focused' >/dev/null 2>&1; then
            return 0
        fi
    done
    return 1
}

qual_env_xdg ime
qual_fixture

if ((run_ime)); then
    ime_write_fcitx_profile
    if ime_start_fcitx; then
        qual_log PASS "fcitx5 running on the session bus"
    else
        qual_fail "fcitx5 did not start"
    fi
fi

qual_start_app
if ! qual_wait_window; then
    qual_fail "no window appeared"
    if [[ $backend = niri ]]; then
        qual_log NOTE "niri state: WAYLAND_DISPLAY=$WAYLAND_DISPLAY NIRI_SOCKET=${NIRI_SOCKET:-} runtime=$XDG_RUNTIME_DIR"
        niri msg --json windows 2>&1 | head -c 2000 >&2
        niri msg --json workspaces 2>&1 | head -c 2000 >&2
        qual_window_ids 2>&1 | head -c 2000 >&2
    fi
    qual_summary
    exit 1
fi
qual_check_log_clean || qual_fail "settings fixture rejected"
qual_focus_window
# accesskit_unix activates its AT-SPI adapter only once org.a11y.Status
# IsEnabled flips to true. Enable it once per launch, after the window and the
# app's AccessKit event loop are up, and let the change reach the bus before
# any pyatspi field search below.
sleep 0.3
qual_enable_a11y
sleep 0.5
if ((run_ime)); then
    qual_capture_frame ime-baseline || qual_fail "baseline frame missing"
fi

# --- G8: preedit and commit ---------------------------------------------------

if ((run_ime)); then
    if ime_focus_field field-focus; then
        qual_log PASS "editable text field focused"
    else
        qual_fail "no editable text field found or focusable"
    fi

    if ime_activate_pinyin; then
        qual_log PASS "pinyin input method active ($(fcitx5-remote -n 2>/dev/null))"
    else
        qual_fail "pinyin input method did not activate"
    fi

    if qual_type nihao; then
        sleep 1
        qual_capture_frame ime-preedit || qual_fail "preedit frame missing"
        d=$(qual_compare_ae "$QUAL_OUT/frames/ime-baseline.png" \
            "$QUAL_OUT/frames/ime-preedit.png" || echo 0)
        qual_check "$((d >= PREEDIT_DELTA_MIN ? 0 : 1))" "preedit visible (delta=$d)"
        json=$(ime_read_field field-preedit)
        t=$(ime_field_text "$json")
        qual_check "$([[ $t != *你好* ]] && echo 0 || echo 1)" \
            "preedit not committed while shown (text='$t')"
    else
        qual_fail "typing nihao not delivered"
    fi

    if qual_key space; then
        sleep 1
        qual_capture_frame ime-committed || qual_fail "commit frame missing"
        json=$(ime_read_field field-committed)
        t=$(ime_field_text "$json")
        qual_check "$([[ $t == 你好 ]] && echo 0 || echo 1)" \
            "commit leaves 你好 in the field (text='$t')"
    else
        qual_fail "commit key (space) not delivered"
    fi
    qual_check_log_clean || qual_fail "corrupt config after IME sequence"
fi

# --- G9: clipboard ------------------------------------------------------------

if ((run_clip)); then
    qual_setup_gate clipboard
    qual_out_suffix "$backend"
    qual_log NOTE "app stdout still streams to $QUAL_WORK/out/ime-$backend/app-ime.log"

    ime_clear_field() {
        local try i t json
        for try in $(seq 1 5); do
            for ((i = 0; i < 8; i++)); do
                qual_key BackSpace || return 1
            done
            sleep 0.3
            json=$(ime_read_field "field-clear-$try")
            t=$(ime_field_text "$json")
            [[ -z $t ]] && return 0
        done
        return 1
    }

    if ! ime_focus_field clip-focus; then
        qual_fail "field lost focus before clipboard case"
    fi
    if ime_clear_field; then
        qual_log PASS "field cleared"
    else
        qual_fail "field did not clear"
    fi

    if clip_write "$IME_SRC"; then
        qual_log PASS "clipboard seeded"
    else
        qual_fail "clipboard seed failed"
    fi

    if qual_key ctrl+v; then
        sleep 0.8
        qual_capture_frame clip-pasted || qual_fail "paste frame missing"
        json=$(ime_read_field field-pasted)
        t=$(ime_field_text "$json")
        qual_check "$([[ $t == "$IME_SRC" ]] && echo 0 || echo 1)" \
            "paste equals source (text='$t')"
    else
        qual_fail "ctrl+v not delivered"
    fi

    # negative control: a sentinel must be replaced by the copy
    if clip_write "$CLIP_SENTINEL"; then
        if qual_key ctrl+a && sleep 0.3 && qual_key ctrl+c; then
            sleep 0.8
            clip=
            for try in $(seq 1 20); do
                clip=$(clip_read 2>/dev/null) || clip=
                [[ $clip == "$IME_SRC" ]] && break
                sleep 0.15
            done
            if [[ $clip != "$IME_SRC" ]]; then
                types=$(wl-paste --list-types 2>&1) || types="list-types failed"
                qual_log NOTE "clipboard mismatch types=$(printf '%s' "$types" | tr '\n' ',')"
            fi
            json=$(ime_read_field field-copied)
            t=$(ime_field_text "$json")
            qual_capture_frame clip-copied || qual_fail "copy frame missing"
            qual_check "$([[ $clip == "$IME_SRC" && $clip == "$t" ]] && echo 0 || echo 1)" \
                "copy equals field content (clip='${clip:-<none>}' text='$t')"
            qual_check "$([[ $clip != "$CLIP_SENTINEL" ]] && echo 0 || echo 1)" \
                "copy replaced the sentinel on the clipboard"
        else
            qual_fail "ctrl+a/ctrl+c not delivered"
        fi
    else
        qual_fail "sentinel clipboard write failed"
    fi
fi

((run_ime)) && ime_stop_fcitx
qual_summary
rc=$?
qual_log DONE "ime artifacts in $QUAL_WORK/out/ime-$backend, clipboard in $QUAL_WORK/out/clipboard-$backend"
exit $rc

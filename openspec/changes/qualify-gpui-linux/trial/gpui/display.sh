#!/usr/bin/env bash
set -euo pipefail

mode=${1:?expected x11, wayland, wayland-2x or replay}
binary=$(realpath "${2:?expected the release binary}")
output=${3:?expected a fresh output directory}
if [[ ${4:-} != --session ]]; then
    mkdir "$output"
    export XDG_RUNTIME_DIR
    XDG_RUNTIME_DIR=$(mktemp -d "$(realpath "$output")/session.XXXXXXXX")
    export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config" XDG_DATA_HOME="$XDG_RUNTIME_DIR/data"
    export XDG_CACHE_HOME="$XDG_RUNTIME_DIR/cache" XDG_STATE_HOME="$XDG_RUNTIME_DIR/state"
    unset DISPLAY XAUTHORITY WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
    exec timeout -k 3s 100s xvfb-run -a -e /dev/stderr -s '-screen 0 1280x800x24 -nolisten tcp' \
        dbus-run-session -- bash "$0" "$mode" "$binary" "$output" --session
fi

scale=1
case "$mode" in
    replay)
        expected="X11 scale=1"
        command=(timeout -k 3s 85s "$binary" --replay)
        ;;
    x11)
        expected="X11 scale=1"
        command=("$binary")
        ;;
    wayland|wayland-2x)
        [[ $mode == wayland ]] || scale=2
        expected="Wayland scale=$scale"
        command=(weston -B x11 --renderer=pixman --shell=kiosk -S gpui-test --no-config
            --width="$((1200 / scale))" --height="$((750 / scale))" --scale="$scale"
            -- env -u DISPLAY -u XAUTHORITY "$binary")
        ;;
    *) exit 2 ;;
esac
"${command[@]}" > "$output/frame.txt" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT

for ((i = 0; i < 150; i++)); do
    kill -0 "$pid"
    if [[ -s $output/frame.txt ]] && grep -q "^FRAME backend=$expected " "$output/frame.txt"; then
        break
    fi
    sleep 0.1
done
grep "^FRAME backend=$expected " "$output/frame.txt"
target=
while read -r window; do
    geometry=$(xdotool getwindowgeometry --shell "$window")
    if grep -Eq '^WIDTH=(1000|1200)$' <<< "$geometry"; then
        target=$window
        break
    fi
done < <(xdotool search --onlyvisible --maxdepth 1 --name '.*')
xdotool windowfocus --sync "${target:?no trial window}"
xdotool mousemove --window "$target" 935 420

capture() {
    sleep "${2:-1}"
    ffmpeg -v error -n -f x11grab -draw_mouse 0 -window_id "$target" -i "$DISPLAY" \
        -frames:v 1 -threads 1 "$output/$1.png"
    kill -0 "$pid"
}

if [[ $mode == replay ]]; then
    until grep -q '^RESULT ticks=6000 ' "$output/frame.txt"; do
        kill -0 "$pid"
        sleep 0.1
    done
    capture final 0.1
    wait "$pid"
    trap - EXIT
    grep '^RESULT ' "$output/frame.txt"
    exit 0
fi

region() {
    ffmpeg -v error -i "$output/$1.png" -vf "crop=$2" -threads 1 -f hash -
}

rows="500:$((200 * scale)):0:$((58 * scale))"
status="$((125 * scale)):$((55 * scale)):0:0"
capture before
xdotool key space
capture after
collapsed=$(region before "$rows")
expanded=$(region after "$rows")
if [[ $collapsed == "$expanded" ]]; then
    echo 'Space did not change the frame' >&2
    exit 1
fi
xdotool key e
capture edit
xdotool key x Return
capture saved
editing=$(region edit "$rows")
saved=$(region saved "$rows")
if [[ $expanded == "$editing" || $expanded == "$saved" || $editing == "$saved" ]]; then
    echo 'Editing did not change the source row or close the modal' >&2
    exit 1
fi

click_control() {
    xdotool mousemove --window "$target" "$(($1 * scale))" "$((28 * scale))" click 1
    xdotool mousemove --window "$target" 935 420
}

click_control 350
capture canceled
click_control 465
capture retried
pending=$(region saved "$status")
canceled=$(region canceled "$status")
retried=$(region retried "$status")
if [[ $canceled == "$pending" || $retried != "$pending" ]]; then
    echo 'Cancel and Retry did not change and restore the pending state' >&2
    exit 1
fi

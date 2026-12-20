#!/usr/bin/env bash
# Host side of the GTK feed drain diagnosis: copy the probe scripts and the
# harness into the scratch mount, then run one probe configuration inside the
# bounded container.
#
# Usage: run.sh <config> [build] [key=value ...]
#   build: gtk (default) or candidate
#   key=value: cpus=<n> and gpu=<0|1> steer the container, every other key
#              goes to probe.sh unchanged
#
# Configurations:
#   D5-inject D5-inject-capture                              measure-phase keyed input on nested niri
#   D0-xvfb D0-sway-pixman D0-sway-gpu D0-xwayland D0-niri   drain, no capture, no input
#   D1 D1-cpus8                                              harness capture load on nested niri
#   D2-niri D2-sway                                          WAYLAND_DEBUG=1 on the app only
#   L1-120 L1-144                                            outer headless sway output mode
#   L2-cairo L2-gl L2-ngl L2-vulkan                          GTK renderer override
#   L3                                                       outer headless sway on pixman
#   L4                                                       harness capture paced at 20 fps
#   custom                                                   every setting from key=value
#
# D3 and D4 need no configuration: every probe samples per-thread CPU and reads
# /proc/<pid>/maps, and GTK rows run with GDK_DEBUG=renderer.
set -uo pipefail

here=$(cd -- "$(dirname -- "$0")" && pwd) || exit 1
harness=$(cd -- "$here/../fullapp" && pwd) || exit 1
scratch=${BOUNDED_WORK:-$HOME/.cache/omp/scratch/v2ray-rs-ship-retire}
image=${BOUNDED_IMAGE:-v2ray-rs-qual:arch}

config=${1:-}
[[ -n $config ]] || {
    echo 'usage: run.sh <config> [build] [key=value ...]' >&2
    exit 1
}
shift
build=gtk
if [[ $# -gt 0 && $1 != *=* ]]; then
    build=$1
    shift
fi
case $build in gtk | candidate) ;; *)
    echo "unknown build: $build" >&2
    exit 1
    ;;
esac

rung=
gpu=1
cpus=4
capture=0
capture_fps=0
sway_renderer=
sway_mode=
gsk_renderer=
wayland_debug=0
inject=0

case $config in
D0-xvfb) rung=xvfb gpu=0 ;;
D0-sway-pixman) rung=sway gpu=0 sway_renderer=pixman ;;
D0-sway-gpu) rung=sway gpu=1 ;;
D0-xwayland) rung=xwayland gpu=1 ;;
D0-niri) rung=niri gpu=1 ;;
D1) rung=niri gpu=1 capture=1 ;;
D1-cpus8) rung=niri gpu=1 capture=1 cpus=8 ;;
D2-niri) rung=niri gpu=1 wayland_debug=1 ;;
D2-sway) rung=sway gpu=1 wayland_debug=1 ;;
L1-120) rung=niri gpu=1 sway_mode=1920x1080@120Hz ;;
L1-144) rung=niri gpu=1 sway_mode=1920x1080@144Hz ;;
L2-cairo) rung=niri gpu=1 gsk_renderer=cairo ;;
L2-gl) rung=niri gpu=1 gsk_renderer=gl ;;
L2-ngl) rung=niri gpu=1 gsk_renderer=ngl ;;
L2-vulkan) rung=niri gpu=1 gsk_renderer=vulkan ;;
L3) rung=niri gpu=1 sway_renderer=pixman ;;
L4) rung=niri gpu=1 capture=1 capture_fps=20 ;;
D5-inject) rung=niri gpu=1 inject=1 ;;
D5-inject-capture) rung=niri gpu=1 inject=1 capture=1 ;;
custom) ;;
*)
    echo "unknown config: $config" >&2
    exit 1
    ;;
esac

probe_extra=()
for arg in "$@"; do
    key=${arg%%=*}
    value=${arg#*=}
    case $key in
    rung | cpus | gpu)
        printf -v "$key" '%s' "$value"
        ;;
    rung | build | capture | capture_fps | sway_renderer | sway_mode | gsk_renderer | \
        wayland_debug | gdk_debug | sampler | maps | t1 | t2 | maps_at | gtk_bin | candidate_bin | \
        inject)
        probe_extra+=("$arg")
        ;;
    *)
        echo "unknown setting: $key" >&2
        exit 1
        ;;
    esac
done

[[ -n $rung ]] || {
    echo "config $config needs rung=<xvfb|sway|xwayland|niri>" >&2
    exit 1
}
[[ $cpus =~ ^[0-9]+$ ]] || {
    echo "not a number: $cpus" >&2
    exit 1
}
case $gpu in 0 | 1) ;; *)
    echo "gpu must be 0 or 1" >&2
    exit 1
    ;;
esac

command -v rsync >/dev/null || {
    echo 'rsync is required' >&2
    exit 1
}
case $build in
gtk)
    [[ -x $scratch/bin/gtk-keyed/v2ray-rs ]] || {
        echo "GTK baseline missing: $scratch/bin/gtk-keyed/v2ray-rs" >&2
        exit 2
    }
    ;;
candidate)
    [[ -x $scratch/bin/candidate/v2ray-rs ]] || {
        echo "candidate missing: $scratch/bin/candidate/v2ray-rs" >&2
        exit 2
    }
    ;;
esac
if ! docker image inspect "$image" >/dev/null 2>&1; then
    echo "container image missing: $image" >&2
    exit 2
fi

mkdir -p "$scratch/gtk-drain" "$scratch/fullapp" || exit 1
rsync -a --delete --exclude evidence/ --exclude __pycache__/ \
    "$here/" "$scratch/gtk-drain/" || exit 1
rsync -a --exclude evidence/ --exclude __pycache__/ \
    "$harness/" "$scratch/fullapp/" || exit 1

args=(
    "rung=$rung"
    "build=$build"
    "capture=$capture"
    "capture_fps=$capture_fps"
    "sway_renderer=$sway_renderer"
    "sway_mode=$sway_mode"
    "gsk_renderer=$gsk_renderer"
    "wayland_debug=$wayland_debug"
    "inject=$inject"
)
args+=("${probe_extra[@]}")

. "$harness/lib.sh"
export QUAL_WITH_GPU=$gpu
export QUAL_WITH_WAYLAND=0
export QUAL_CPUS=$cpus

printf 'probe %s %s: %s\n' "$config" "$build" "${args[*]}"
qual_docker gtk-drain/probe.sh "$config" "${args[@]}"
rc=$?
printf 'record: %s\n' "$scratch/out/gtk-drain/$config/record.json"
exit "$rc"

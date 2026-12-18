#!/usr/bin/env bash
# G7 accessibility gate runner: one invocation per backend. a11y.py --spawn
# owns the fixture, the session bus, the app process and the AT-SPI walk, and
# drops its tree dumps in /work/out/a11y-<backend>.
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

[[ $# = 1 ]] || {
    echo "usage: a11y-run.sh [xvfb|xwayland|niri|sway]" >&2
    exit 2
}
qual_setup_gate a11y
if [[ $1 = sway ]]; then
    export QUAL_USE_VK=1
fi
qual_backend_start "$1" || exit 1
trap 'qual_backend_stop' EXIT
exec python3 "$QUAL_LIB_DIR/a11y.py" --spawn --out "$QUAL_OUT_ROOT/a11y-$1"

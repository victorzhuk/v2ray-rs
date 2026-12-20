#!/usr/bin/env bash
# U9 launch check: start each build on xvfb, verify window, process count,
# GTK library mapping, and clean SIGTERM exit. Writes one JSON array to
# /work/out/gtk-build/launch-check.json and exits 1 on any failed expectation.
set -uo pipefail

. /work/fullapp/lib.sh
export PYTHONDONTWRITEBYTECODE=1

QUAL_GATE=gtk-build
QUAL_OUT=$QUAL_OUT_ROOT/gtk-build
QUAL_RUN=$QUAL_WORK/run/gtk-build
mkdir -p "$QUAL_OUT/frames" "$QUAL_RUN" || exit 1
QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
: >"$QUAL_HARNESS_LOG"
rows=$QUAL_OUT/rows.tsv
: >"$rows"

export QUAL_APP_ID=v2ray-rs
export V2RAY_RS_QUAL_WORKLOAD=0

app_pid=
cleanup() {
    qual_stop_app "${app_pid:-}"
    qual_backend_stop
}
trap cleanup EXIT
trap 'exit 2' TERM INT

qual_backend_start xvfb || {
    qual_log FAIL 'cannot start xvfb backend'
    exit 2
}
# Restore absolute backend socket paths before each profile relinks them.
backend_display=${WAYLAND_DISPLAY:-}
backend_sway=${SWAYSOCK:-}
backend_niri=${NIRI_SOCKET:-}
case_xdg() {
    if [[ -n $backend_display ]]; then export WAYLAND_DISPLAY=$backend_display; fi
    if [[ -n $backend_sway ]]; then export SWAYSOCK=$backend_sway; fi
    if [[ -n $backend_niri ]]; then export NIRI_SOCKET=$backend_niri; fi
    qual_env_xdg "$1"
}

app_pids() {
    local target=$1 proc exe
    for proc in /proc/[0-9]*; do
        exe=$(readlink -f "$proc/exe" 2>/dev/null) || continue
        if [[ $exe == "$target" ]]; then
            printf '%s\n' "${proc#/proc/}"
        fi
    done
    return 0
}

elapsed_s() {
    awk -v start="$1" -v end="$2" 'BEGIN { printf "%.3f", end - start }'
}

labels=(gtk-only combined gtk-keyed candidate)
bins=(
    /work/bin/gtk-only/v2ray-rs
    /work/bin/combined/v2ray-rs
    /work/bin/gtk-keyed/v2ray-rs
    /work/bin/candidate/v2ray-rs
)
expect_gtk_values=(true false true false)

for idx in "${!labels[@]}"; do
    label=${labels[$idx]}
    binary=${bins[$idx]}
    expect_gtk=${expect_gtk_values[$idx]}
    binary_missing=false
    sha=-
    window_found=false
    processes=0
    gtk_mapped=false
    exit_status=-
    exit_s=-
    qual_log INFO "row $label: $binary"

    if [[ ! -x $binary ]]; then
        binary_missing=true
        qual_log FAIL "row $label: binary missing: $binary"
    else
        sha=$(qual_binary_sha256 "$binary" || true)
        [[ -n $sha ]] || sha=-
        rm -rf -- "$QUAL_RUN/$label"
        export QUAL_APP_BIN=$binary
        app_pid=
        QUAL_APP_PID=
        if case_xdg "$label"; then
            qual_fixture
            qual_start_app
            app_pid=$QUAL_APP_PID
            if qual_wait_window "$QUAL_WINDOW_WAIT"; then
                window_found=true
            fi
            target=$(readlink -f "$binary" 2>/dev/null || true)
            [[ -n $target ]] || target=$binary
            pids=()
            mapfile -t pids < <(app_pids "$target")
            processes=${#pids[@]}
            for pid in "${pids[@]}"; do
                if grep -Eq 'libgtk-4|libadwaita' "/proc/$pid/maps" 2>/dev/null; then
                    gtk_mapped=true
                    break
                fi
            done
            start=$(date +%s.%N)
            kill -TERM "$app_pid" 2>/dev/null || true
            if ! qual_wait_exit "$app_pid" 5; then
                kill -KILL "$app_pid" 2>/dev/null || true
                qual_wait_exit "$app_pid" 5 || true
            fi
            end=$(date +%s.%N)
            exit_s=$(elapsed_s "$start" "$end")
            exit_status=0
            wait "$app_pid" 2>/dev/null || exit_status=$?
            app_pid=
            QUAL_APP_PID=
        else
            qual_log FAIL "row $label: cannot prepare XDG tree"
        fi
    fi

    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
        "$label" "$binary" "$binary_missing" "$sha" "$window_found" \
        "$processes" "$gtk_mapped" "$exit_status" "$exit_s" "$expect_gtk" >>"$rows"
done

json_out=$QUAL_OUT/launch-check.json
rc=0
python3 - "$rows" "$json_out" <<'PY' || rc=$?
import json
import sys

rows_path, out_path = sys.argv[1], sys.argv[2]
rows = []
ok = True
with open(rows_path) as fh:
    for line in fh:
        line = line.rstrip("\n")
        if not line:
            continue
        parts = line.split("\t")
        if len(parts) != 10:
            sys.stderr.write("bad row: %s\n" % line)
            sys.exit(2)
        label, binary, missing, sha, window, procs, gtk, status, exit_s, expect_gtk = parts
        row = {
            "label": label,
            "binary": binary,
            "binary_missing": missing == "true",
            "sha256": None if sha == "-" else sha,
            "window_found": window == "true",
            "processes": int(procs),
            "gtk_mapped": gtk == "true",
            "exit_status": None if status == "-" else int(status),
            "exit_s": None if exit_s == "-" else float(exit_s),
        }
        rows.append(row)
        row_ok = (
            not row["binary_missing"]
            and row["window_found"]
            and row["processes"] == 1
            and row["gtk_mapped"] == (expect_gtk == "true")
            and row["exit_status"] == 0
            and row["exit_s"] is not None
            and row["exit_s"] <= 5.0
        )
        ok = ok and row_ok

with open(out_path, "w") as fh:
    json.dump(rows, fh, indent=2)
    fh.write("\n")
print(json.dumps(rows, indent=2))
sys.exit(0 if ok else 1)
PY
exit "$rc"

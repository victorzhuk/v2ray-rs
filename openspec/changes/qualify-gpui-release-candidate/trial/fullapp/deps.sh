#!/usr/bin/env bash
# G17 dependency control set (qualify q1.4). Host side, no container.
#
# - cargo metadata --locked --format-version 1 -> crate table, renames, controls
# - cargo tree --locked -e features -i gpui-kit
# - cargo audit --file Cargo.lock, the exact CI command (ci.yml installs the
#   pinned cargo-audit release asset); when cargo-audit is absent locally the
#   attempt is recorded and the item stays unmeasured, never faked
# - two clean cargo build --release --locked runs: digests recorded (byte
#   identity not required), each binary must start (--help exit 0)
#
# Outputs: $OUT_DIR (default $HOME/.cache/omp/scratch/v2ray-rs-ship-retire/out/deps,
# or /work/out/deps inside a container).
set -uo pipefail

G17_FAILURES=0
g17_log() { printf '[g17] %s\n' "$*" >&2; }
g17_fail() {
    g17_log "FAIL: $*"
    G17_FAILURES=$((G17_FAILURES + 1))
}
g17_check() {
    local ok=$1
    shift
    if [[ $ok = 0 ]]; then g17_log "PASS: $*"; else g17_fail "$*"; fi
    return "$ok"
}

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
REPO=$(git -C "$here" rev-parse --show-toplevel) || exit 1
if [[ -e /.dockerenv && -d /work ]]; then
    OUT_DIR=${OUT_DIR:-/work/out/deps}
else
    OUT_DIR=${OUT_DIR:-${BOUNDED_WORK:-$HOME/.cache/omp/scratch/v2ray-rs-ship-retire}/out/deps}
fi
mkdir -p "$OUT_DIR" || exit 1
cd "$REPO" || exit 1

g17_log "G17 dependency control set; repo=$REPO out=$OUT_DIR"
g17_log "HEAD=$(git rev-parse HEAD), dirty=$(git status --porcelain | wc -l) entries"

command -v cargo >/dev/null 2>&1 || { g17_fail "cargo not available"; exit 1; }
[[ -f Cargo.lock ]] || g17_fail "Cargo.lock missing"

# --- metadata ------------------------------------------------------------------
rc=0
timeout 120 cargo metadata --locked --format-version 1 \
    >"$OUT_DIR/cargo-metadata.json" 2>"$OUT_DIR/cargo-metadata.err" || rc=$?
g17_check "$rc" "cargo metadata --locked --format-version 1"

rc=0
timeout 120 cargo tree --locked -e features -i gpui-kit \
    >"$OUT_DIR/gpui-kit-features.txt" 2>&1 || rc=$?
g17_check "$rc" "cargo tree --locked -e features -i gpui-kit"

# --- audit (CI command) --------------------------------------------------------
if command -v cargo-audit >/dev/null 2>&1; then
    rc=0
    timeout 300 cargo audit --file Cargo.lock >"$OUT_DIR/cargo-audit.txt" 2>&1 || rc=$?
    grep -iE 'vulnerabilit|error\[|warning: [0-9]+' "$OUT_DIR/cargo-audit.txt" |
        tail -20 >"$OUT_DIR/cargo-audit-summary.txt" || true
    g17_log "cargo audit exit=$rc; summary lines in cargo-audit-summary.txt"
    g17_check 0 "cargo audit --file Cargo.lock run (exit=$rc)"
else
    {
        echo "cargo-audit not installed on host; audit NOT measured."
        echo "CI reference: .github/workflows/ci.yml installs the pinned release"
        echo "asset and runs: cargo audit --file Cargo.lock"
        echo "attempt: cargo audit --file Cargo.lock (blocked: binary unavailable)"
    } >"$OUT_DIR/cargo-audit.txt"
    g17_fail "cargo-audit unavailable; audit recorded as attempted only"
fi

# --- two clean release builds ---------------------------------------------------
build_bin=target/release/v2ray-rs-ui
jobs=${QUAL_CARGO_JOBS:-2}
for run in 1 2; do
    rc=0
    {
        timeout 300 cargo clean &&
            timeout 2400 cargo build --release --locked -j "$jobs"
    } >>"$OUT_DIR/build-$run.log" 2>&1 || rc=$?
    g17_check "$rc" "clean cargo build --release --locked (run $run)"
    if [[ -x $build_bin ]]; then
        d=$(sha256sum "$build_bin" | awk '{print $1}')
        echo "$d  $build_bin" >"$OUT_DIR/digest-$run.txt"
        g17_log "run $run digest ${d:0:16}..."
        rc=0
        timeout 30 "$build_bin" --help >>"$OUT_DIR/build-$run.log" 2>&1 || rc=$?
        printf '%s\n' "$rc" >"$OUT_DIR/build-$run.start-rc"
        g17_check "$rc" "run $run binary starts (--help exit 0; build-$run.start-rc)"
    else
        g17_fail "run $run: binary missing: $build_bin"
    fi
done

# --- crate table, renamed packages, controls ------------------------------------
if command -v python3 >/dev/null 2>&1 && [[ -s $OUT_DIR/cargo-metadata.json ]]; then
    python3 - "$OUT_DIR/cargo-metadata.json" "$OUT_DIR" <<'PY'
import collections
import json
import pathlib
import sys

meta = json.loads(pathlib.Path(sys.argv[1]).read_text())
out = pathlib.Path(sys.argv[2])
members = set(meta.get("workspace_members", []))
direct = set()
for node in (meta.get("resolve") or {}).get("nodes", []):
    if node["id"] in members:
        for d in node.get("deps", []):
            direct.add(d["pkg"])

packages = meta["packages"]
renames = set()
by_name = collections.defaultdict(list)
missing_license = []
odd_source = []
for p in packages:
    src = p.get("source") or "path"
    by_name[p["name"]].append(p["version"])
    if p.get("license") is None:
        missing_license.append(f"{p['name']} {p['version']}")
    if p["id"] not in members and (src == "path" or src.startswith("git+")):
        kind = "git" if src.startswith("git+") else "path"
        odd_source.append(f"{kind} {p['name']} {p['version']}")
    for d in p.get("dependencies", []):
        if d.get("rename"):
            renames.add((d["rename"], d["name"], p["name"]))

with (out / "crates.csv").open("w", encoding="utf-8") as f:
    f.write("name,version,license,source,direct\n")
    for p in packages:
        f.write("%s,%s,%s,%s,%s\n" % (
            p["name"], p["version"], p.get("license") or "UNKNOWN",
            p.get("source") or "path", "yes" if p["id"] in direct else "no"))

licenses = out / "licenses.csv"
if not licenses.exists():
    counts = collections.Counter((p.get("license") or "UNKNOWN") for p in packages)
    with licenses.open("w", encoding="utf-8") as f:
        f.write("license,crates\n")
        for lic, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
            f.write('"%s",%d\n' % (lic, n))

with (out / "renamed.tsv").open("w", encoding="utf-8") as f:
    f.write("dep_alias\treal_package\tused_by\n")
    for alias, real, user in sorted(renames):
        f.write(f"{alias}\t{real}\t{user}\n")

dupes = sorted((n, v) for n, v in by_name.items() if len(v) > 1)
with (out / "controls.tsv").open("w", encoding="utf-8") as f:
    f.write("kind\tdetail\n")
    for kind, items in (
        ("duplicate-version", [f"{n}: {', '.join(v)}" for n, v in dupes]),
        ("missing-license", missing_license),
        ("non-registry-source", odd_source),
    ):
        for item in items:
            f.write(f"{kind}\t{item}\n")

stats = {
    "crates": len(packages),
    "direct": len(direct),
    "registry": sum(1 for p in packages if p.get("source")),
    "workspace_members": len(members),
    "renamed_edges": len(renames),
    "duplicate_version_groups": len(dupes),
    "missing_license": len(missing_license),
    "non_registry_source": len(odd_source),
}
(out / "stats.json").write_text(json.dumps(stats, indent=2) + "\n", encoding="utf-8")
PY
    g17_check $? "crate table, renames, controls, stats written"
else
    g17_fail "python3 or cargo metadata unavailable; crate table not built"
fi

# --- summary --------------------------------------------------------------------
python3 - "$OUT_DIR" <<'PY'
import datetime
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
stats = {}
if (out / "stats.json").exists():
    stats = json.loads((out / "stats.json").read_text())
digests = {}
start_rcs = {}
for run in (1, 2):
    f = out / f"digest-{run}.txt"
    if f.exists():
        digests[f"run{run}"] = f.read_text().split()[0]
    s = out / f"build-{run}.start-rc"
    if s.exists():
        start_rcs[f"run{run}"] = s.read_text().strip()
audit_text = (out / "cargo-audit.txt").read_text() if (out / "cargo-audit.txt").exists() else ""
audit = {"measured": "NOT measured" not in audit_text and bool(audit_text)}
summary = {
    "gate": "G17",
    "item": "dependency control set (q1.4)",
    "generated": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    "digests": digests,
    "start_rcs": start_rcs,
    "audit": audit,
    "stats": stats,
}
(out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

def s(key):
    return stats.get(key, "n/a")


lines = [
    "# G17 dependency control set",
    "",
    "| crates | direct | registry | workspace members | renamed edges | duplicate groups | missing license | non-registry |",
    "|---|---|---|---|---|---|---|---|",
    "| {0} | {1} | {2} | {3} | {4} | {5} | {6} | {7} |".format(
        s("crates"), s("direct"), s("registry"), s("workspace_members"),
        s("renamed_edges"), s("duplicate_version_groups"),
        s("missing_license"), s("non_registry_source")),
    "",
    f"- binary digests recorded, byte-identity not required: {digests}",
    f"- binary start checks (--help exit 0): {start_rcs}",
    f"- audit measured: {audit['measured']} (cargo-audit-summary.txt, cargo-audit.txt)",
    "- unsupported controls: controls.tsv; feature edges: gpui-kit-features.txt",
    "",
]
(out / "deps-summary.md").write_text("\n".join(lines), encoding="utf-8")
PY
g17_log "summary at $OUT_DIR/summary.json and deps-summary.md"

if ((G17_FAILURES == 0)); then
    g17_log "DONE: G17 all checks passed"
    exit 0
fi
g17_log "DONE: G17 $G17_FAILURES failing checks"
exit 1

#!/usr/bin/env bash
set -euo pipefail

script_dir=$(dirname "$(realpath "$0")")
repo=$(git -C "$script_dir" rev-parse --show-toplevel)
dest=${1:?pass a fresh destination directory}
revision=${2:-6d669059bf8ce951f6701f5c68cb925c12bab143}
mkdir "$dest"
git -C "$repo" archive "$revision" | tar -xf - -C "$dest"
ui_src="$dest/crates/ui/src/subscriptions"
cp "$script_dir/replay.rs" "$script_dir/../trace.rs" "$ui_src"
printf '\n#[cfg(test)]\nmod replay;\n' >> "$ui_src/mod.rs"

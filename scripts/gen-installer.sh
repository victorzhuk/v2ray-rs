#!/usr/bin/env bash
# Bakes the release version and artifact digest into a copy of install.sh.
# The repository copy keeps its @VERSION@/@SHA256@ placeholders, so it accepts a
# download only when the release publishes a matching .sha256 beside it.
set -euo pipefail

if [[ $# -ne 4 ]]; then
    echo "usage: gen-installer.sh VERSION TARBALL_PATH DEB_PATH OUTPUT_PATH" >&2
    exit 2
fi

version=$1
tarball=$2
deb=$3
output=$4
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

[[ -f $tarball ]] || { echo "no such tarball: $tarball" >&2; exit 1; }
[[ -f $deb ]] || { echo "no such deb: $deb" >&2; exit 1; }

hash_file() {
    local path=$1 out
    out=$(sha256sum -b "$path") || { echo "sha256sum failed for $path" >&2; exit 1; }
    printf '%s\n' "$out" | awk 'NR==1 {print $1}'
}

sha=$(hash_file "$tarball")
deb_sha=$(hash_file "$deb")

sed -e "s|@VERSION@|${version}|" \
    -e "s|@SHA256@|${sha}|" \
    -e "s|@DEB_SHA256@|${deb_sha}|" \
    "$repo/scripts/install.sh" >"$output"
chmod +x "$output"

# Assert the *result*, not merely that a substitution happened. The generated
# installer decides whether it is pinned by inspecting the shape of these
# values, so that is exactly what has to hold here.
assert_pinned() {
    local name=$1 pattern=$2 value
    value=$(sed -n "s/^${name}=\"\(.*\)\"\$/\1/p" "$output")
    if [[ ! $value =~ $pattern ]]; then
        echo "generated installer has an unusable ${name}: '${value}'" >&2
        exit 1
    fi
}

assert_pinned APP_VERSION '^[0-9]'
assert_pinned ARTIFACT_SHA256 '^[0-9a-f]{64}$'
assert_pinned DEB_SHA256 '^[0-9a-f]{64}$'

if grep -q '@VERSION@\|@SHA256@\|@DEB_SHA256@' "$output"; then
    echo "placeholders left unsubstituted in $output" >&2
    exit 1
fi

echo "$output ($version, sha256 $sha, deb sha256 $deb_sha)"

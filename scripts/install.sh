#!/bin/sh
# shellcheck shell=dash
# shellcheck disable=SC2039  # local is non-POSIX but universally available
#
# v2ray-rs installer.
#
#   curl -fsSL https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh | sh
#
# Environment:
#   V2RAY_RS_INSTALL_DIR    install prefix (default: $HOME/.local)
#   V2RAY_RS_INSTALL_METHOD install method: tarball (default) or deb (root)
#   V2RAY_RS_VERSION        pin a release, e.g. 0.16.1 (default: latest)
#   V2RAY_RS_NO_MODIFY_PATH set to 1 to leave shell rc files alone
#   V2RAY_RS_DOWNLOAD_URL   override the release asset base URL
#   V2RAY_RS_INSTALL_USER_UNIT set to 1 to install a systemd user unit (non-root)

set -u

# Some ksh builds have no `local`; mksh already aliases it.
has_local() {
    # shellcheck disable=SC2034
    local _probe
}
has_local 2>/dev/null || alias local=typeset

APP_NAME="v2ray-rs"
REPO="victorzhuk/v2ray-rs"
ARTIFACT="v2ray-rs-x86_64-linux.tar.gz"
DEB_ARTIFACT="v2ray-rs-amd64.deb"
INSTALL_URL="https://github.com/victorzhuk/v2ray-rs/releases/latest/download/install.sh"

# gen-installer.sh rewrites these assignments at release time. Everything
# downstream tests them by *shape* rather than comparing against the placeholder
# text: a blanket substitution would otherwise rewrite the comparisons too and
# turn them into tautologies, silently disabling both pinning and verification.
# Shape checks also reject a substitution that produced something malformed.
APP_VERSION="@VERSION@"
ARTIFACT_SHA256="@SHA256@"
DEB_SHA256="@DEB_SHA256@"

# Releases up to GTK_LAST_VERSION link GTK4/libadwaita dynamically; newer
# releases ship the GPUI frontend (libxcb + libxkbcommon).
GTK_LAST_VERSION="0.22.1"
GTK_MIN="4.18"
ADW_MIN="1.7"

# Defer $HOME/.local expansion until tarball mode is selected so --deb works
# when HOME is unset under sudo and set -u.
if [ -n "${V2RAY_RS_INSTALL_DIR+x}" ]; then
    PREFIX_EXPLICIT=1
    PREFIX="$V2RAY_RS_INSTALL_DIR"
else
    PREFIX_EXPLICIT=0
    PREFIX=""
fi
INSTALL_METHOD_ENV="${V2RAY_RS_INSTALL_METHOD:-}"
INSTALL_METHOD="tarball"
DEB_FLAG=0
NO_MODIFY_PATH="${V2RAY_RS_NO_MODIFY_PATH:-0}"
PRINT_QUIET=0
PRINT_VERBOSE=0
DO_UNINSTALL=0
_tmp_dir=""

BINS="v2ray-rs v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi v2ray-rsd v2ray-rsctl"
SHARE_FILES="applications/com.github.v2ray-rs.desktop
icons/hicolor/scalable/apps/com.github.v2ray-rs.svg
icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg
icons/hicolor/256x256/apps/com.github.v2ray-rs.png
locale/en_US/LC_MESSAGES/v2ray-rs.mo
locale/ru_RU/LC_MESSAGES/v2ray-rs.mo"
SERVICE_FILES="services/systemd/v2ray-rsd.service
services/systemd/v2ray-rsd.user.service
services/sysusers/v2ray-rs.conf
services/tmpfiles/v2ray-rs.conf
services/sysv/v2ray-rsd"

usage() {
    cat <<EOF
$APP_NAME installer

Downloads the current $APP_NAME release and installs it under a prefix,
defaulting to \$HOME/.local. Installs the release binaries, a desktop entry,
icons, translations, and service templates.

USAGE:
    install.sh [OPTIONS]

OPTIONS:
    -v, --verbose           verbose output
    -q, --quiet             suppress progress output
        --deb               install the Debian/Ubuntu .deb package via apt-get (root only)
        --no-modify-path    do not touch shell rc files (no-op with --deb)
        --uninstall         remove a previous tarball install from the prefix
    -h, --help              print this help

ENVIRONMENT:
    V2RAY_RS_INSTALL_DIR    install prefix (default: \$HOME/.local; rejected with --deb)
    V2RAY_RS_INSTALL_METHOD install method: tarball (default) or deb (root only)
    V2RAY_RS_VERSION        pin a release, e.g. 0.16.1
    V2RAY_RS_NO_MODIFY_PATH set to 1 to leave shell rc files alone (no-op with --deb)
    V2RAY_RS_INSTALL_USER_UNIT set to 1 to install a systemd user unit (rejected with --deb)
EOF
}

say() { [ "$PRINT_QUIET" = 1 ] || echo "$1"; }
say_verbose() { [ "$PRINT_VERBOSE" = 1 ] && echo "$1"; return 0; }

warn() {
    [ "$PRINT_QUIET" = 1 ] && return 0
    local _y _r
    _y=$(tput setaf 3 2>/dev/null || echo '')
    _r=$(tput sgr0 2>/dev/null || echo '')
    echo "${_y}warning${_r}: $1" >&2
}

# A warning that --quiet must not be able to hide. Reserved for the cases where
# the user ends up with an unverified download.
insist() {
    local _y _reset
    _y=$(tput setaf 3 2>/dev/null || echo '')
    _reset=$(tput sgr0 2>/dev/null || echo '')
    echo "${_y}warning${_reset}: $1" >&2
}

err() {
    local _r _reset
    _r=$(tput setaf 1 2>/dev/null || echo '')
    _reset=$(tput sgr0 2>/dev/null || echo '')
    echo "${_r}error${_reset}: $1" >&2
    exit 1
}

check_cmd() { command -v "$1" >/dev/null 2>&1; }
need_cmd() { check_cmd "$1" || err "need '$1' (command not found)"; }
ensure() { "$@" || err "command failed: $*"; }

main() {
    parse_args "$@"
    resolve_install_method
    V2RAY_RS_VERSION=${V2RAY_RS_VERSION:-}
    V2RAY_RS_VERSION=${V2RAY_RS_VERSION#v}

    if [ "$INSTALL_METHOD" = "deb" ]; then
        install_deb
        return 0
    fi

    if [ "$PREFIX_EXPLICIT" -eq 0 ]; then
        PREFIX="$HOME/.local"
    fi
    validate_prefix

    if [ "$DO_UNINSTALL" = 1 ]; then
        uninstall
        return 0
    fi

    need_cmd uname
    need_cmd mktemp
    need_cmd tar
    need_cmd install
    need_cmd cmp
    need_cmd rm
    downloader --check

    check_arch
    check_runtime_deps

    local _dir _file _url
    # `ensure` cannot abort from inside $( ): err's exit only kills the subshell.
    _tmp_dir=$(mktemp -d) || err "could not create a temporary directory"
    _dir="$_tmp_dir"
    trap 'rm -rf "${_tmp_dir:-}"' EXIT
    trap 'trap - INT TERM; rm -rf "${_tmp_dir:-}"; exit 130' INT
    trap 'trap - INT TERM; rm -rf "${_tmp_dir:-}"; exit 143' TERM
    _file="$_dir/$ARTIFACT"
    _url="$(artifact_url)"

    say "downloading $APP_NAME from $_url"
    downloader "$_url" "$_file" || err "download failed: $_url"
    verify_checksum "$_file" "$_url"

    ensure tar xf "$_file" --no-same-owner --strip-components 1 -C "$_dir"
    install_tree "$_dir"
    rm -rf "$_tmp_dir"
    _tmp_dir=""

    refresh_desktop_caches
    [ "$NO_MODIFY_PATH" = 1 ] || setup_path
    print_tun_instructions
}

validate_prefix() {
    case "$PREFIX" in
        "") err "V2RAY_RS_INSTALL_DIR must not be empty" ;;
        /*) ;;
        *) err "V2RAY_RS_INSTALL_DIR must be an absolute path: $PREFIX" ;;
    esac
    case "$PREFIX" in
        *'
'*) err "V2RAY_RS_INSTALL_DIR must not contain newlines" ;;
    esac
    case "/$PREFIX/" in
        */../*) err "V2RAY_RS_INSTALL_DIR must not contain '..' path segments: $PREFIX" ;;
    esac
    while [ "$PREFIX" != "/" ] && [ "${PREFIX%/}" != "$PREFIX" ]; do
        PREFIX=${PREFIX%/}
    done
}

parse_args() {
    for arg in "$@"; do
        case "$arg" in
            -h|--help) usage; exit 0 ;;
            -v|--verbose) PRINT_VERBOSE=1 ;;
            -q|--quiet) PRINT_QUIET=1 ;;
            --deb) DEB_FLAG=1 ;;
            --no-modify-path) NO_MODIFY_PATH=1 ;;
            --uninstall) DO_UNINSTALL=1 ;;
            *) err "unknown option $arg (try --help)" ;;
        esac
    done
}

resolve_install_method() {
    case "$INSTALL_METHOD_ENV" in
        ""|tarball|deb) ;;
        *) err "unknown V2RAY_RS_INSTALL_METHOD: $INSTALL_METHOD_ENV (expected tarball or deb)" ;;
    esac
    if [ "$DEB_FLAG" -eq 1 ] && [ "$INSTALL_METHOD_ENV" = "tarball" ]; then
        err "--deb conflicts with V2RAY_RS_INSTALL_METHOD=tarball"
    fi
    if [ "$DEB_FLAG" -eq 1 ] || [ "$INSTALL_METHOD_ENV" = "deb" ]; then
        INSTALL_METHOD="deb"
    else
        INSTALL_METHOD="tarball"
    fi
}

deb_artifact_url() {
    if [ -n "${V2RAY_RS_DOWNLOAD_URL:-}" ]; then
        echo "$V2RAY_RS_DOWNLOAD_URL"
    elif [ -n "${V2RAY_RS_VERSION:-}" ]; then
        echo "https://github.com/$REPO/releases/download/v$V2RAY_RS_VERSION/$DEB_ARTIFACT"
    elif is_pinned_version; then
        echo "https://github.com/$REPO/releases/download/v$APP_VERSION/$DEB_ARTIFACT"
    else
        echo "https://github.com/$REPO/releases/latest/download/$DEB_ARTIFACT"
    fi
}

warn_deb_path_shadowing() {
    local _name _found _dir _canon
    for _name in v2ray-rs v2ray-rsd v2ray-rsctl; do
        _found=$(command -v "$_name" 2>/dev/null) || continue
        case "$_found" in
            /*) ;;
            *) continue ;;
        esac
        _dir=$(dirname "$_found")
        _canon=$(cd -P "$_dir" 2>/dev/null && pwd -P) || _canon="$_dir"
        if [ "$_canon" != "/usr/bin" ]; then
            warn "$_found shadows /usr/bin/$_name on PATH (note: sudo PATH may differ from your shell PATH)"
        fi
    done
}

install_deb() {
    local _file _url _cand_ver _inst_info _inst_status _inst_ver _apt_extra _install_rc _post_status

    if [ "$DO_UNINSTALL" = 1 ]; then
        err "--uninstall is not supported with --deb; use 'sudo apt remove v2ray-rs' or 'sudo apt purge v2ray-rs'"
    fi
    if [ "$PREFIX_EXPLICIT" -eq 1 ]; then
        err "V2RAY_RS_INSTALL_DIR is not supported with --deb"
    fi
    case "${V2RAY_RS_INSTALL_USER_UNIT:-0}" in
        ""|0) ;;
        *) err "V2RAY_RS_INSTALL_USER_UNIT is not supported with --deb" ;;
    esac

    need_cmd id
    if [ "$(id -u)" -ne 0 ]; then
        err "--deb installs system-wide and requires root; re-run with:
    curl -fsSL $INSTALL_URL | sudo sh -s -- --deb"
    fi

    need_cmd apt-get
    need_cmd dpkg
    need_cmd dpkg-deb
    need_cmd dpkg-query
    need_cmd uname
    need_cmd mktemp
    need_cmd rm
    need_cmd chmod
    need_cmd awk
    need_cmd dirname
    downloader --check
    check_cmd sha256sum || err "sha256sum not found; refusing to install an unverified download"
    check_arch

    _tmp_dir=$(mktemp -d) || err "could not create a temporary directory"
    trap 'rm -rf "${_tmp_dir:-}"' EXIT
    trap 'trap - INT TERM; rm -rf "${_tmp_dir:-}"; exit 130' INT
    trap 'trap - INT TERM; rm -rf "${_tmp_dir:-}"; exit 143' TERM
    # apt-get treats a relative path as a package name/regex and reads local
    # packages as the unprivileged _apt user.
    _tmp_dir=$(cd -P "$_tmp_dir" && pwd -P) || err "could not resolve temporary directory"
    ensure chmod 0755 "$_tmp_dir"
    _file="$_tmp_dir/$DEB_ARTIFACT"
    _url="$(deb_artifact_url)"

    say "downloading $APP_NAME Debian package from $_url"
    downloader "$_url" "$_file" || err "download failed: $_url"
    verify_checksum "$_file" "$_url" "$DEB_SHA256" "$DEB_ARTIFACT"
    ensure chmod 0644 "$_file"

    _cand_ver=$(dpkg-deb -f "$_file" Version) || err "could not read Version from $_file"
    [ -n "$_cand_ver" ] || err "package $_file has an empty Version field"

    _inst_info=$(dpkg-query -W -f='${db:Status-Status} ${Version}\n' "$APP_NAME" 2>/dev/null || true)
    _inst_status=${_inst_info%% *}
    _inst_ver=""
    if [ "$_inst_info" != "$_inst_status" ]; then
        _inst_ver=${_inst_info#* }
    fi

    _apt_extra=""
    if [ "$_inst_status" = "installed" ] && [ -n "$_inst_ver" ]; then
        if dpkg --compare-versions "$_cand_ver" eq "$_inst_ver"; then
            _apt_extra="--reinstall"
        elif dpkg --compare-versions "$_cand_ver" lt "$_inst_ver"; then
            if [ -n "${V2RAY_RS_VERSION:-}" ] || [ -n "${V2RAY_RS_DOWNLOAD_URL:-}" ]; then
                _apt_extra="--allow-downgrades"
            else
                err "refusing to downgrade installed $APP_NAME $_inst_ver to $_cand_ver (set V2RAY_RS_VERSION or V2RAY_RS_DOWNLOAD_URL explicitly to allow downgrades)"
            fi
        fi
    fi

    _install_rc=0
    if [ -n "$_apt_extra" ]; then
        DEBIAN_FRONTEND=noninteractive apt-get install -y "$_apt_extra" "$_file" || _install_rc=$?
    else
        DEBIAN_FRONTEND=noninteractive apt-get install -y "$_file" || _install_rc=$?
    fi
    if [ "$_install_rc" -ne 0 ]; then
        _post_status=$(dpkg-query -W -f='${db:Status-Status}\n' "$APP_NAME" 2>/dev/null || true)
        case "$_post_status" in
            half-configured|unpacked)
                err "apt-get install failed with $APP_NAME in state '$_post_status'; not retrying"
                ;;
        esac
        DEBIAN_FRONTEND=noninteractive apt-get update || err "apt-get update failed after apt-get install error"
        if [ -n "$_apt_extra" ]; then
            DEBIAN_FRONTEND=noninteractive apt-get install -y "$_apt_extra" "$_file" || err "apt-get install failed after apt-get update"
        else
            DEBIAN_FRONTEND=noninteractive apt-get install -y "$_file" || err "apt-get install failed after apt-get update"
        fi
    fi

    rm -rf "$_tmp_dir"
    _tmp_dir=""
    warn_deb_path_shadowing
    say "everything's installed"
}

check_arch() {
    local _os _cpu
    _os=$(uname -s)
    _cpu=$(uname -m)
    [ "$_os" = Linux ] || err "$APP_NAME is Linux-only (detected $_os)"
    case "$_cpu" in
        x86_64|amd64) ;;
        *) err "no prebuilt binaries for $_cpu; build from source: https://github.com/$REPO#from-source" ;;
    esac
}

# Post-promotion releases ship the GPUI frontend (libxcb + libxkbcommon), so
# the default selection -- "latest", or the pin baked into a generated installer
# -- always uses the GPUI check. Only an explicit V2RAY_RS_VERSION override can
# select a historical GTK release (<= $GTK_LAST_VERSION, GTK4/libadwaita), and
# that comparison stays version-aware. Fail here with an actionable message
# instead of leaving the user with a loader error on first launch.
uses_gpui_runtime() {
    if [ -z "${V2RAY_RS_VERSION:-}" ]; then
        return 0
    fi
    local _base
    _base=${V2RAY_RS_VERSION%%-*}

    case "$_base" in
        "" | *[!0-9.]* | *.*.*.*) return 1 ;;
    esac
    case "$_base" in
        *.*.*) ;;
        *) return 1 ;;
    esac

    ! version_at_most "$_base" "$GTK_LAST_VERSION"
}

check_gpui_runtime_deps() {
    local _missing=""

    if check_cmd ldconfig; then
        ldconfig -p 2>/dev/null | grep -q 'libxcb\.so\.1' || _missing="$_missing libxcb.so.1"
        ldconfig -p 2>/dev/null | grep -q 'libxkbcommon\.so\.0' || _missing="$_missing libxkbcommon.so.0"
        ldconfig -p 2>/dev/null | grep -q 'libxkbcommon-x11\.so\.0' || _missing="$_missing libxkbcommon-x11.so.0"
    else
        warn "cannot verify libxcb / libxkbcommon runtime libraries are installed (no ldconfig)"
        return 0
    fi

    [ -z "$_missing" ] && return 0

    cat >&2 <<EOF
error: missing runtime dependencies:$_missing

  Debian/Ubuntu   sudo apt install libxcb1 libxkbcommon0 libxkbcommon-x11-0
  Fedora          sudo dnf install libxcb libxkbcommon libxkbcommon-x11
  Arch            sudo pacman -S libxcb libxkbcommon libxkbcommon-x11
EOF
    exit 1
}

check_runtime_deps() {
    if uses_gpui_runtime; then
        check_gpui_runtime_deps
        return 0
    fi

    local _missing="" _unverified="" _ver

    if check_cmd pkg-config; then
        _ver=$(pkg-config --modversion gtk4 2>/dev/null) || _ver=""
        if [ -n "$_ver" ]; then
            version_at_least "$_ver" "$GTK_MIN" ||
                _missing="$_missing gtk4>=$GTK_MIN"
        elif pkg-config --exists gtk4 2>/dev/null; then
            pkg-config --atleast-version="$GTK_MIN" gtk4 2>/dev/null ||
                _missing="$_missing gtk4>=$GTK_MIN"
        else
            _unverified="$_unverified gtk4"
        fi
        _ver=$(pkg-config --modversion libadwaita-1 2>/dev/null) || _ver=""
        if [ -n "$_ver" ]; then
            version_at_least "$_ver" "$ADW_MIN" ||
                _missing="$_missing libadwaita>=$ADW_MIN"
        elif pkg-config --exists libadwaita-1 2>/dev/null; then
            pkg-config --atleast-version="$ADW_MIN" libadwaita-1 2>/dev/null ||
                _missing="$_missing libadwaita>=$ADW_MIN"
        else
            _unverified="$_unverified libadwaita"
        fi
    else
        _unverified=" gtk4 libadwaita"
    fi

    if [ -n "$_unverified" ]; then
        if check_cmd ldconfig; then
            # Without development metadata only presence is checkable, not the version.
            case " $_unverified " in
                *" gtk4 "*) ldconfig -p 2>/dev/null | grep -q 'libgtk-4\.so' ||
                    _missing="$_missing gtk4" ;;
            esac
            case " $_unverified " in
                *" libadwaita "*) ldconfig -p 2>/dev/null | grep -q 'libadwaita-1\.so' ||
                    _missing="$_missing libadwaita" ;;
            esac
            _unverified=""
        fi
    fi

    if [ -n "$_missing" ]; then
        cat >&2 <<EOF
error: missing runtime dependencies:$_missing

  Debian/Ubuntu   sudo apt install libgtk-4-1 libadwaita-1-0
  Fedora          sudo dnf install gtk4 libadwaita
  Arch            sudo pacman -S gtk4 libadwaita

  GTK $GTK_MIN and libadwaita $ADW_MIN are the minimum.
EOF
        exit 1
    fi

    if [ -n "$_unverified" ]; then
        warn "cannot verify GTK $GTK_MIN / libadwaita $ADW_MIN are installed (no pkg-config metadata or ldconfig for:$_unverified)"
    fi
    return 0
}

# A substituted version starts with a digit; the placeholder does not.
is_pinned_version() {
    case "$APP_VERSION" in
        [0-9]*) return 0 ;;
        *) return 1 ;;
    esac
}

# The version this install actually targets: an explicit override wins, then
# the baked release pin.
selected_version() {
    if [ -n "${V2RAY_RS_VERSION:-}" ]; then
        printf '%s\n' "$V2RAY_RS_VERSION"
    else
        printf '%s\n' "$APP_VERSION"
    fi
}

# Last release that shipped the three-binary layout (v2ray-rs, v2ray-rs-netctl,
# v2ray-rs-run). Everything newer, and the unversioned development tree,
# carries v2ray-rs-antidpi as well.
ANTIDPI_BASELINE="0.21.0"

# Last release without the daemon, CLI, and service templates.
SERVICES_BASELINE="0.23.1"

# Strips leading zeros so a numeric comparison cannot read a field as octal.
version_field() {
    local _f="$1"
    while [ "$_f" != "${_f#0}" ]; do
        _f=${_f#0}
    done
    [ -n "$_f" ] || _f=0
    printf '%s\n' "$_f"
}

# True when $1 is a valid MAJOR.MINOR.PATCH version <= $2.
version_at_most() {
    local _ver="$1" _limit="$2" _f _i _v1 _v2 _v3 _l1 _l2 _l3

    case "$_ver" in
        "" | *[!0-9.]* | *.*.*.*) return 1 ;;
    esac
    case "$_ver" in
        *.*.*) ;;
        *) return 1 ;;
    esac

    _i=${_ver#*.}
    _v1=${_ver%%.*} _v2=${_i%%.*} _v3=${_i#*.}
    for _f in "$_v1" "$_v2" "$_v3"; do
        case "$_f" in
            "" | *[!0-9]*) return 1 ;;
        esac
    done

    _i=${_limit#*.}
    _l1=${_limit%%.*} _l2=${_i%%.*} _l3=${_i#*.}

    _v1=$(version_field "$_v1") _v2=$(version_field "$_v2") _v3=$(version_field "$_v3")
    _l1=$(version_field "$_l1") _l2=$(version_field "$_l2") _l3=$(version_field "$_l3")

    [ "$_v1" -lt "$_l1" ] && return 0
    [ "$_v1" -gt "$_l1" ] && return 1
    [ "$_v2" -lt "$_l2" ] && return 0
    [ "$_v2" -gt "$_l2" ] && return 1
    [ "$_v3" -le "$_l3" ]
}

# True when $1 is a dotted numeric version at least $2. Missing trailing
# fields count as zero, so "4.18" matches "4.18.0".
version_at_least() {
    local _ver="$1" _min="$2" _v _m

    case "$_ver" in
        "" | *[!0-9.]* | .* | *. | *..*) return 1 ;;
    esac
    case "$_min" in
        "" | *[!0-9.]* | .* | *. | *..*) return 1 ;;
    esac

    while [ -n "$_ver" ] || [ -n "$_min" ]; do
        case "$_ver" in
            *.*) _v=${_ver%%.*}; _ver=${_ver#*.} ;;
            *) _v=$_ver; _ver="" ;;
        esac
        case "$_min" in
            *.*) _m=${_min%%.*}; _min=${_min#*.} ;;
            *) _m=$_min; _min="" ;;
        esac
        [ -n "$_v" ] || _v=0
        [ -n "$_m" ] || _m=0
        _v=$(version_field "$_v")
        _m=$(version_field "$_m")
        [ "$_v" -gt "$_m" ] && return 0
        [ "$_v" -lt "$_m" ] && return 1
    done
    return 0
}

# True when $1 is a stable MAJOR.MINOR.PATCH release at or before
# $ANTIDPI_BASELINE. Newer releases, "latest", pre-release suffixes, and
# anything unparseable return false and keep the current four-binary layout.
is_historical_version() {
    version_at_most "$1" "$ANTIDPI_BASELINE"
}

# True when $1 is a stable release at or before $SERVICES_BASELINE. Pre-release
# strings and anything unparseable return false and keep the service set.
is_pre_services_version() {
    version_at_most "$1" "$SERVICES_BASELINE"
}

# Which binaries the selected release must ship. The current release, and the
# unversioned development tree tracking latest, always ships the anti-DPI
# helper; only an explicitly selected release at or before $ANTIDPI_BASELINE
# ships three binaries. Requiring the complete set up front keeps a damaged or
# version-mismatched archive from overwriting a working install and then
# failing halfway.
required_bins() {
    echo "v2ray-rs v2ray-rs-netctl v2ray-rs-run"

    local _sel
    _sel=$(selected_version)

    if ! is_pre_services_version "$_sel"; then
        echo "v2ray-rsd v2ray-rsctl"
    fi

    # The target is the pin itself: no override, or an override naming the
    # pinned release.
    if is_pinned_version && [ "$_sel" = "$APP_VERSION" ]; then
        echo "v2ray-rs-antidpi"
        return 0
    fi
    # The unversioned development default resolves to "latest".
    if ! is_pinned_version && [ -z "${V2RAY_RS_VERSION:-}" ]; then
        echo "v2ray-rs-antidpi"
        return 0
    fi

    # An explicit selection that differs from the pin: historical releases
    # keep the three-binary layout, everything else the four-binary one.
    if is_historical_version "$_sel"; then
        return 0
    fi
    echo "v2ray-rs-antidpi"
}

# A substituted digest is exactly 64 lowercase hex characters.
is_valid_sha256() {
    case "$1" in
        "" | *[!0-9a-f]*) return 1 ;;
    esac
    [ "${#1}" -eq 64 ]
}

is_pinned_sha256() {
    is_valid_sha256 "$ARTIFACT_SHA256"
}

artifact_url() {
    if [ -n "${V2RAY_RS_DOWNLOAD_URL:-}" ]; then
        echo "$V2RAY_RS_DOWNLOAD_URL"
    elif [ -n "${V2RAY_RS_VERSION:-}" ]; then
        echo "https://github.com/$REPO/releases/download/v$V2RAY_RS_VERSION/$ARTIFACT"
    elif is_pinned_version; then
        echo "https://github.com/$REPO/releases/download/v$APP_VERSION/$ARTIFACT"
    else
        echo "https://github.com/$REPO/releases/latest/download/$ARTIFACT"
    fi
}

# The baked digest describes exactly one artifact, so it only applies when
# nothing has redirected the download somewhere else.
baked_digest_applies_for() {
    is_valid_sha256 "$1" || return 1
    [ -z "${V2RAY_RS_DOWNLOAD_URL:-}" ] || return 1
    [ -z "${V2RAY_RS_VERSION:-}" ] || [ "${V2RAY_RS_VERSION:-}" = "$APP_VERSION" ]
}

baked_digest_applies() {
    baked_digest_applies_for "$ARTIFACT_SHA256"
}

# Prefers the digest baked into this script, since that one was fixed when the
# script was published. Falls back to the `.sha256` published beside the
# artifact, which only proves the download was not corrupted in transit.
resolve_expected_sha256() {
    local _url="$1" _side="$2.sha256" _pinned="${3:-$ARTIFACT_SHA256}" _want

    if baked_digest_applies_for "$_pinned"; then
        echo "$_pinned"
        return 0
    fi

    if downloader "$_url.sha256" "$_side" 2>/dev/null; then
        _want=$(awk 'NR==1 {print $1}' "$_side")
        is_valid_sha256 "$_want" || _want=""
    fi

    [ -n "${_want:-}" ] || return 1
    echo "$_want"
}

verify_checksum() {
    local _file="$1" _url="$2" _pinned="${3:-$ARTIFACT_SHA256}" _label="${4:-$ARTIFACT}" _want _got _hashed

    check_cmd sha256sum || err "sha256sum not found; refusing to install an unverified download"

    _want=$(resolve_expected_sha256 "$_url" "$_file" "$_pinned") ||
        err "no checksum available for this download; refusing to install it"

    # Check the verifier's exit status on the complete output first: parsing a
    # digest out of a failed run would trust whatever it printed before dying.
    _hashed=$(sha256sum -b "$_file") || err "could not hash $_file"
    _got=$(printf '%s\n' "$_hashed" | awk 'NR==1 {print $1}')
    case "$_got" in
        "" | *[!0-9a-f]*) err "could not hash $_file; sha256sum printed no usable digest" ;;
    esac
    [ "$_got" = "$_want" ] || err "checksum mismatch
    want: $_want
    got:  $_got"

    if baked_digest_applies_for "$_pinned"; then
        say_verbose "checksum ok (pinned in this installer)"
    else
        say "checksum ok (from $_label.sha256; not pinned by this installer)"
    fi
}

# Rejects symlinked directories on the way to $1 (a path relative to the
# extracted payload): install -D follows them, so a corrupted or hostile
# archive could scatter files outside the staging tree.
reject_payload_symlinks() {
    local _src="$1" _file="$2" _dir

    _dir=$(dirname "$_file")
    while [ "$_dir" != . ]; do
        if [ -L "$_src/$_dir" ]; then
            err "archive path $_file crosses the symlinked directory $_dir; refusing to follow it"
        fi
        _dir=$(dirname "$_dir")
    done
}

# Rejects a required payload file that is missing, a symlink, unreadable, or
# zero bytes: install -D would follow the link or copy an empty binary, and
# -f alone accepts several malformed archives.
require_payload_file() {
    local _src="$1" _rel="$2"
    local _path="$1/$2"

    [ -e "$_path" ] || [ -L "$_path" ] || err "archive is missing $_rel"
    [ ! -L "$_path" ] || err "archive $_rel is a symlink; refusing to install it"
    [ -f "$_path" ] || err "archive $_rel is not a regular file"
    [ -r "$_path" ] || err "archive $_rel is unreadable; refusing a partial install"
    [ -s "$_path" ] || err "archive $_rel is empty; refusing a partial install"
    reject_payload_symlinks "$_src" "$_rel"
}

canonical_prefix() {
    local _cp

    if [ -d "$PREFIX" ]; then
        _cp=$(cd -P "$PREFIX" 2>/dev/null && pwd -P) || _cp="$PREFIX"
        printf '%s\n' "$_cp"
    else
        printf '%s\n' "$PREFIX"
    fi
}

is_system_prefix() {
    case "$(canonical_prefix)" in
        /usr|/usr/local) return 0 ;;
    esac
    return 1
}

can_render_prefix() {
    case "$PREFIX/bin" in
        *[!A-Za-z0-9._+@:/-]*) return 1 ;;
    esac
    return 0
}

# Replaces every literal /usr/bin/ in SRC with $PREFIX/bin/ and writes DST.
# awk index() avoids regex and escape processing entirely.
render_template() {
    local _src="$1" _dst="$2" _cand _dir

    _dir=$(dirname "$_dst")
    mkdir -p "$_dir" || err "cannot create $_dir"
    _cand="${_dst}.tmp.$$"
    RENDER_PREFIX_BIN="$PREFIX/bin/" awk '
        {
            out = ""
            line = $0
            while ((pos = index(line, "/usr/bin/")) > 0) {
                out = out substr(line, 1, pos - 1) ENVIRON["RENDER_PREFIX_BIN"]
                line = substr(line, pos + length("/usr/bin/"))
            }
            print out line
        }' "$_src" >"$_cand" || err "cannot render $_src to $_dst"
    mv -f "$_cand" "$_dst" || err "cannot install rendered $_dst"
}

print_template_install_commands() {
    local _share="$PREFIX/share/v2ray-rs/services"

    if ! can_render_prefix; then
        say "service templates stay in $_share"
        return 0
    fi
    say "service templates stay in $_share; they reference /usr/bin paths."
    say "Render them with the absolute prefix $PREFIX/bin before copying;"
    say "an unmodified copy keeps /usr/bin paths:"
    say "    sed 's#/usr/bin/#$PREFIX/bin/#g' \"$_share/systemd/v2ray-rsd.service\" | sudo install -Dm644 /dev/stdin /usr/lib/systemd/system/v2ray-rsd.service"
    say "    sed 's#/usr/bin/#$PREFIX/bin/#g' \"$_share/systemd/v2ray-rsd.user.service\" | sudo install -Dm644 /dev/stdin /usr/lib/systemd/user/v2ray-rsd.service"
    say "    sed 's#/usr/bin/#$PREFIX/bin/#g' \"$_share/sysusers/v2ray-rs.conf\" | sudo install -Dm644 /dev/stdin /usr/lib/sysusers.d/v2ray-rs.conf"
    say "    sed 's#/usr/bin/#$PREFIX/bin/#g' \"$_share/tmpfiles/v2ray-rs.conf\" | sudo install -Dm644 /dev/stdin /usr/lib/tmpfiles.d/v2ray-rs.conf"
    say "    sed 's#/usr/bin/#$PREFIX/bin/#g' \"$_share/sysv/v2ray-rsd\" | sudo install -Dm755 /dev/stdin /etc/init.d/v2ray-rsd"
}

install_system_services() {
    local _share="$PREFIX/share/v2ray-rs/services" _r="$_tmp_dir/render-service" _init=0

    render_template "$_share/systemd/v2ray-rsd.service" "$_r/systemd/v2ray-rsd.service"
    render_template "$_share/systemd/v2ray-rsd.user.service" "$_r/systemd/v2ray-rsd.user.service"
    render_template "$_share/sysusers/v2ray-rs.conf" "$_r/sysusers/v2ray-rs.conf"
    render_template "$_share/tmpfiles/v2ray-rs.conf" "$_r/tmpfiles/v2ray-rs.conf"

    ensure install -Dm644 "$_r/systemd/v2ray-rsd.service" "$PREFIX/lib/systemd/system/v2ray-rsd.service"
    ensure install -Dm644 "$_r/systemd/v2ray-rsd.user.service" "$PREFIX/lib/systemd/user/v2ray-rsd.service"
    ensure install -Dm644 "$_r/sysusers/v2ray-rs.conf" "$PREFIX/lib/sysusers.d/v2ray-rs.conf"
    ensure install -Dm644 "$_r/tmpfiles/v2ray-rs.conf" "$PREFIX/lib/tmpfiles.d/v2ray-rs.conf"

    if [ -d /etc/init.d ]; then
        render_template "$_share/sysv/v2ray-rsd" "$_r/sysv/v2ray-rsd"
        ensure install -Dm755 "$_r/sysv/v2ray-rsd" /etc/init.d/v2ray-rsd
        _init=1
    fi

    say "system service files are installed disabled; provision and reload first:"
    say "    sudo systemd-sysusers"
    say "    sudo systemd-tmpfiles --create"
    say "    sudo systemctl daemon-reload"
    say ""
    say "Optional profile migration, before enabling the service; stop the"
    say "source and target daemons first and wait for them to exit:"
    say "    systemctl --user stop v2ray-rsd.service"
    say "    v2ray-rsctl daemon stop"
    say "    sudo systemctl stop v2ray-rsd.service"
    if [ "$_init" -eq 1 ]; then
        say "    sudo /etc/init.d/v2ray-rsd stop"
    fi
    say "    sudo v2ray-rsd import-user-data --source-config \"\$HOME/.config/v2ray-rs\" --source-data \"\$HOME/.local/share/v2ray-rs\" --source-state \"\$HOME/.local/state/v2ray-rs\""
    say ""
    say "To enable and start the service:"
    say "    sudo systemctl enable --now v2ray-rsd.service"
    if [ "$_init" -eq 1 ]; then
        say "    sudo update-rc.d v2ray-rsd defaults && sudo service v2ray-rsd start"
    fi
}

install_user_unit() {
    local _share="$PREFIX/share/v2ray-rs/services" _dest _rendered

    if ! can_render_prefix; then
        say "service templates stay in $_share"
        return 0
    fi

    _dest="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/v2ray-rsd.service"
    _rendered="$_tmp_dir/render-user/v2ray-rsd.service"
    render_template "$_share/systemd/v2ray-rsd.user.service" "$_rendered"

    if [ ! -e "$_dest" ]; then
        ensure install -Dm644 "$_rendered" "$_dest"
        say "  user unit installed to $_dest"
    elif cmp -s "$_rendered" "$_dest"; then
        say_verbose "user unit $_dest is unchanged"
    else
        say "existing user unit $_dest differs; leaving it unchanged"
    fi

    say "to enable the user service, run:"
    say "    systemctl --user daemon-reload && systemctl --user enable --now v2ray-rsd.service"
}

install_service_integration() {
    local _is_root="$1"

    if [ "$_is_root" -eq 1 ]; then
        if is_system_prefix; then
            if can_render_prefix; then
                install_system_services
            else
                say "service templates stay in $PREFIX/share/v2ray-rs/services"
            fi
        else
            print_template_install_commands
        fi
    elif [ "${V2RAY_RS_INSTALL_USER_UNIT:-0}" = 1 ]; then
        install_user_unit
    fi
}

remove_rendered() {
    local _src="$1" _dst="$2" _cand="$3"

    [ -e "$_dst" ] || return 0
    if [ ! -r "$_src" ]; then
        say "leaving $_dst (template $_src is missing)"
        return 0
    fi
    render_template "$_src" "$_cand"
    if cmp -s "$_cand" "$_dst"; then
        rm -f "$_dst" || err "cannot remove $_dst"
        say_verbose "  removed $_dst"
    else
        say "leaving modified $_dst"
    fi
}

install_tree() {
    local _src="$1" _bin _rel _is_root=0 _bins _with_services=0

    [ "$(id -u)" -eq 0 ] && _is_root=1
    _bins=$(required_bins)
    # A development payload stamped with the pre-services baseline still
    # carries the daemon. Its presence turns on the full service set so a
    # partial payload fails before writes, while pre-daemon archives stay valid.
    if ! is_pre_services_version "$(selected_version)" ||
        [ -e "$_src/bin/v2ray-rsd" ] || [ -L "$_src/bin/v2ray-rsd" ]; then
        _with_services=1
    fi
    if [ "$_with_services" -eq 1 ]; then
        case " $_bins " in
            *" v2ray-rsd "*) ;;
            *) _bins="$_bins v2ray-rsd" ;;
        esac
        case " $_bins " in
            *" v2ray-rsctl "*) ;;
            *) _bins="$_bins v2ray-rsctl" ;;
        esac
    fi

    # Validate the complete planned set for the selected version before the
    # first write to the prefix: a damaged or pre-feature archive must leave
    # an existing install untouched instead of failing halfway through.
    for _bin in $_bins; do
        require_payload_file "$_src" "bin/$_bin"
    done
    for _rel in $SHARE_FILES; do
        require_payload_file "$_src" "share/$_rel"
    done
    if [ "$_with_services" -eq 1 ]; then
        for _rel in $SERVICE_FILES; do
            require_payload_file "$_src" "share/v2ray-rs/$_rel"
        done
    fi
    require_payload_file "$_src" "LICENSE"

    say "installing to $PREFIX"
    for _bin in $_bins; do
        # A user-owned setuid copy is a no-op and a misleading half-install;
        # leave the wrapper out unless this install can actually own it as root.
        if [ "$_bin" = "v2ray-rs-run" ] && [ "$_is_root" -eq 0 ]; then
            say_verbose "  skipping bin/$_bin (setuid install requires root)"
            continue
        fi
        ensure install -Dm755 "$_src/bin/$_bin" "$PREFIX/bin/$_bin"
        say "  bin/$_bin"
    done

    for _rel in $SHARE_FILES; do
        ensure install -Dm644 "$_src/share/$_rel" "$PREFIX/share/$_rel"
    done

    if [ "$_with_services" -eq 1 ]; then
        for _rel in $SERVICE_FILES; do
            ensure install -Dm644 "$_src/share/v2ray-rs/$_rel" "$PREFIX/share/v2ray-rs/$_rel"
        done
    fi

    ensure install -Dm644 "$_src/LICENSE" "$PREFIX/share/licenses/$APP_NAME/LICENSE"

    if [ "$_with_services" -eq 1 ]; then
        install_service_integration "$_is_root"
    fi
    say "everything's installed"
}

uninstall() {
    local _bin _rel _is_root=0 _had_units=0 _share _unit _user_dest

    need_cmd mktemp
    need_cmd cmp
    [ "$(id -u)" -eq 0 ] && _is_root=1
    _tmp_dir=$(mktemp -d) || err "could not create a temporary directory"
    trap 'rm -rf "${_tmp_dir:-}"' EXIT

    say "removing $APP_NAME from $PREFIX"
    for _bin in $BINS; do
        rm -f "$PREFIX/bin/$_bin"
    done
    for _rel in $SHARE_FILES; do
        rm -f "$PREFIX/share/$_rel"
    done
    rm -rf "$PREFIX/share/licenses/$APP_NAME"
    rm -f "$PREFIX/env" "$PREFIX/env.fish"
    rm -f "$HOME/.config/fish/conf.d/$APP_NAME.fish"

    _share="$PREFIX/share/v2ray-rs/services"
    if [ "$_is_root" -eq 1 ] && is_system_prefix; then
        _unit="$PREFIX/lib/systemd/system/v2ray-rsd.service"
        [ -e "$_unit" ] && _had_units=1
        remove_rendered "$_share/systemd/v2ray-rsd.service" "$_unit" "$_tmp_dir/system.service"
        _unit="$PREFIX/lib/systemd/user/v2ray-rsd.service"
        [ -e "$_unit" ] && _had_units=1
        remove_rendered "$_share/systemd/v2ray-rsd.user.service" "$_unit" "$_tmp_dir/lib-user.service"
        remove_rendered "$_share/sysusers/v2ray-rs.conf" "$PREFIX/lib/sysusers.d/v2ray-rs.conf" "$_tmp_dir/sysusers.conf"
        remove_rendered "$_share/tmpfiles/v2ray-rs.conf" "$PREFIX/lib/tmpfiles.d/v2ray-rs.conf" "$_tmp_dir/tmpfiles.conf"
        _unit=/etc/init.d/v2ray-rsd
        [ -e "$_unit" ] && _had_units=1
        remove_rendered "$_share/sysv/v2ray-rsd" "$_unit" "$_tmp_dir/initd"
    fi

    if can_render_prefix; then
        _user_dest="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/v2ray-rsd.service"
        [ -e "$_user_dest" ] && _had_units=1
        remove_rendered "$_share/systemd/v2ray-rsd.user.service" "$_user_dest" "$_tmp_dir/user.service"
    fi

    if [ "$_had_units" -eq 1 ]; then
        say "If you enabled the service, disable it first:"
        say "    sudo systemctl disable --now v2ray-rsd.service"
        say "    systemctl --user disable --now v2ray-rsd.service"
    fi

    rm -rf "$_share"

    # Refresh first so the caches drop our entry, then discard them only where
    # the prefix holds nothing else -- another application may share it.
    refresh_desktop_caches
    prune_cache "$PREFIX/share/applications" mimeinfo.cache
    prune_cache "$PREFIX/share/icons/hicolor" icon-theme.cache
    rm -rf "$_tmp_dir"
    _tmp_dir=""
    say "done. Shell rc files were not modified; drop the '$PREFIX/env' line if you added one."
    say "Privileged helpers relocated by a grant are deliberately left alone;"
    say "they only exist if a grant ran:"
    say "    sudo rm /usr/local/lib/v2ray-rs/v2ray-rs-netctl    # route helper, if granted"
    say "    sudo rm /usr/local/lib/v2ray-rs/v2ray-rs-antidpi   # anti-DPI engine, if granted"
    say "Capabilities granted earlier to your system backend are not revoked automatically;"
    say "review the actual backend binary with its administrator before relying on them."
}

# Removes a generated cache when it is the only thing left under dir, then the
# now-empty directory tree. Leaves a shared prefix untouched.
prune_cache() {
    local _dir="$1" _cache="$2"

    [ -d "$_dir" ] || return 0
    if [ -z "$(find "$_dir" -type f ! -name "$_cache" -print -quit 2>/dev/null)" ]; then
        rm -f "$_dir/$_cache"
        find "$_dir" -type d -empty -delete 2>/dev/null
    fi
    return 0
}

refresh_desktop_caches() {
    check_cmd update-desktop-database && update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1
    check_cmd gtk-update-icon-cache && gtk-update-icon-cache -qtf "$PREFIX/share/icons/hicolor" >/dev/null 2>&1
    return 0
}

setup_path() {
    case ":$PATH:" in
        *":$PREFIX/bin:"*) say_verbose "$PREFIX/bin already on PATH"; return 0 ;;
    esac

    local _env _sh_env_expr _fish_env _fish_env_expr
    _env="$PREFIX/env"
    _sh_env_expr=$(replace_home_sh "$_env")
    _fish_env="$_env.fish"
    _fish_env_expr=$(replace_home_fish "$_fish_env")

    write_env_sh "$PREFIX/bin" "$_env"
    write_env_fish "$PREFIX/bin" "$_fish_env"

    local _touched=0 _zdot
    _zdot="${ZDOTDIR:-$HOME}"
    for _rc in "$HOME/.profile" "$HOME/.bashrc" "$_zdot/.zshrc"; do
        add_source_line "$_rc" "[ -f \"$_sh_env_expr\" ] && . \"$_sh_env_expr\"" "$_rc" && _touched=1
    done
    # Only ever appended to, never created: bash reads ~/.bash_profile *instead
    # of* ~/.profile, so creating one would silently orphan the user's existing
    # login configuration.
    if [ -f "$HOME/.bash_profile" ]; then
        add_source_line "$HOME/.bash_profile" "[ -f \"$_sh_env_expr\" ] && . \"$_sh_env_expr\"" ".bash_profile" && _touched=1
    fi
    if [ -d "$HOME/.config/fish" ]; then
        mkdir -p "$HOME/.config/fish/conf.d"
        add_source_line "$HOME/.config/fish/conf.d/$APP_NAME.fish" \
            "test -f \"$_fish_env_expr\" && source \"$_fish_env_expr\"" "fish" && _touched=1
    fi

    if [ "$_touched" = 1 ]; then
        say ""
        say "To use $APP_NAME now, restart your shell or run:"
        say "    source \"$_sh_env_expr\"        (sh, bash, zsh)"
        say "    source \"$_fish_env_expr\"   (fish)"
    fi
}

# Writes the source line unless the file already has it. Returns 0 when the file
# was modified so the caller knows whether to tell the user to reload.
add_source_line() {
    local _target="$1" _line="$2" _label="$3"

    if [ -f "$_target" ] && grep -Fq "$_line" "$_target"; then
        say_verbose "$_label already sources the env script"
        return 1
    fi
    say_verbose "adding env script to $_target"
    printf '\n%s\n' "$_line" >>"$_target" || return 1
    return 0
}

escape_sh_dquote() {
    printf '%s\n' "$1" | awk '
        BEGIN { bs = "\\" }
        {
            if (NR > 1) printf "\n"
            out = ""
            for (i = 1; i <= length($0); i++) {
                c = substr($0, i, 1)
                if (c == bs || c == "\"" || c == "$" || c == "`") out = out bs c
                else out = out c
            }
            printf "%s", out
        }'
}

escape_fish_dquote() {
    # Backticks are literal inside fish double quotes; escaping them would keep
    # a stray backslash in the path.
    printf '%s\n' "$1" | awk '
        BEGIN { bs = "\\" }
        {
            if (NR > 1) printf "\n"
            out = ""
            for (i = 1; i <= length($0); i++) {
                c = substr($0, i, 1)
                if (c == bs || c == "\"" || c == "$") out = out bs c
                else out = out c
            }
            printf "%s", out
        }'
}

write_env_sh() {
    local _dir_expr _path="$2"
    _dir_expr=$(replace_home_sh "$1")
    cat >"$_path" <<EOF || err "cannot write $_path"
#!/bin/sh
case ":\${PATH}:" in
    *:"$_dir_expr":*) ;;
    *) export PATH="$_dir_expr:\$PATH" ;;
esac
EOF
}

write_env_fish() {
    local _dir_expr _path="$2"
    _dir_expr=$(replace_home_fish "$1")
    cat >"$_path" <<EOF || err "cannot write $_path"
if not contains "$_dir_expr" \$PATH
    set -x PATH "$_dir_expr" \$PATH
end
EOF
}

# Late-bind $HOME so the rc line keeps working if the home directory moves.
# Done with a prefix strip rather than sed: a comma or a regex metacharacter in
# $HOME would break an s,,, expression, and an empty result would produce an
# empty PATH element, which means the current directory.
replace_home_sh() {
    local _rest _escaped
    if [ -n "${HOME:-}" ] && [ "${1#"$HOME"/}" != "$1" ]; then
        _rest=${1#"$HOME"/}
        _escaped=$(escape_sh_dquote "$_rest")
        # shellcheck disable=SC2016  # single quotes keep $HOME literal for late binding
        printf '$HOME/%s\n' "$_escaped"
    else
        _escaped=$(escape_sh_dquote "$1")
        printf '%s\n' "$_escaped"
    fi
}

replace_home_fish() {
    local _rest _escaped
    if [ -n "${HOME:-}" ] && [ "${1#"$HOME"/}" != "$1" ]; then
        _rest=${1#"$HOME"/}
        _escaped=$(escape_fish_dquote "$_rest")
        # shellcheck disable=SC2016  # single quotes keep $HOME literal for late binding
        printf '$HOME/%s\n' "$_escaped"
    else
        _escaped=$(escape_fish_dquote "$1")
        printf '%s\n' "$_escaped"
    fi
}

# Guidance follows the selected release's binary list, never the prefix
# contents: a historical install must not recommend granting a stale
# v2ray-rs-antidpi binary that the payload does not even ship.
print_tun_instructions() {
    local _bindir="$PREFIX/bin"
    local _chgrp _chmod _setcap _features="TUN mode"

    case " $(required_bins | tr '\n' ' ') " in
        *" v2ray-rs-antidpi "*)
            _features="TUN mode and the anti-DPI engine"
            _chgrp="    chgrp v2ray-rs $_bindir/v2ray-rs-netctl $_bindir/v2ray-rs-run $_bindir/v2ray-rs-antidpi
    chmod 0750 $_bindir/v2ray-rs-antidpi
    setcap 'cap_net_admin,cap_net_raw+ep' $_bindir/v2ray-rs-antidpi"
            ;;
        *)
            _chgrp="    chgrp v2ray-rs $_bindir/v2ray-rs-netctl $_bindir/v2ray-rs-run"
            ;;
    esac
    _chmod="    chmod 0750 $_bindir/v2ray-rs-netctl
    chmod 4750 $_bindir/v2ray-rs-run
    setcap 'cap_net_admin+ep' $_bindir/v2ray-rs-netctl"

    if is_nosuid "$_bindir"; then
        insist "$_bindir is on a filesystem mounted nosuid. File capabilities and
         the setuid bit are ignored there, so $_features
         cannot work from this prefix. Use a prefix on a normal mount, or a
         distribution package."
        return 0
    fi

    # v2ray-rs-run is setuid-*root*. Chmod 4750 on a file the invoking user owns
    # makes it setuid to that same user, which is a no-op -- so the recipe below
    # is only meaningful when the install itself ran as root.
    if [ "$(id -u)" -ne 0 ]; then
        cat <<EOF

Installed for your user. Everything except $_features
works as-is.

$_features need helpers owned by root, which a
home-directory install cannot provide. For them, either install system-wide:

    curl -fsSL $INSTALL_URL | sudo env V2RAY_RS_INSTALL_DIR=/usr/local sh

or use a distribution package (on Debian/Ubuntu: curl -fsSL $INSTALL_URL | sudo sh -s -- --deb; on Arch: yay -S v2ray-rs-bin), which sets the
helper privileges up for you.

You also need a backend: v2ray, xray, or sing-box.
EOF
        return 0
    fi

    cat <<EOF

Installed system-wide. To finish enabling $_features, run:

    groupadd --system v2ray-rs
    useradd --system --no-create-home --shell /usr/sbin/nologin v2ray-rs-bypass
$_chgrp
$_chmod
    usermod -aG v2ray-rs <your-user>

Log out and back in for the group to take effect.

You also need a backend: v2ray, xray, or sing-box.
EOF
}

# Longest matching mount point in /proc/self/mounts wins, mirroring how the app
# itself decides whether a prefix can hold file capabilities.
is_nosuid() {
    local _path="$1" _cur _suffix="" _resolved _parent _best="" _best_opts="" _mp _opts

    [ -r /proc/self/mounts ] || return 1
    _cur="$_path"
    while [ ! -d "$_cur" ] && [ "$_cur" != "/" ]; do
        _suffix="/${_cur##*/}$_suffix"
        _parent=${_cur%/*}
        [ -n "$_parent" ] || _parent=/
        _cur="$_parent"
    done
    if _resolved=$(cd -P "$_cur" 2>/dev/null && pwd -P); then
        if [ "$_resolved" = "/" ]; then
            _path="${_suffix:-/}"
        else
            _path="$_resolved$_suffix"
        fi
    fi
    # Mount points are escaped in /proc/self/mounts; a space is \040. Without
    # un-escaping, a path under such a mount silently falls back to / and the
    # nosuid warning is never printed.
    while read -r _ _mp _ _opts _; do
        case "$_mp" in
            *\\*) _mp=$(printf '%b' "$(printf '%s' "$_mp" | sed 's/\\\([0-7][0-7][0-7]\)/\\0\1/g')") ;;
        esac
        if [ "$_mp" = / ] || [ "$_path" = "$_mp" ] \
            || [ "${_path#"$_mp"/}" != "$_path" ]; then
            if [ "${#_mp}" -ge "${#_best}" ]; then
                _best="$_mp"
                _best_opts="$_opts"
            fi
        fi
    done </proc/self/mounts

    [ -n "$_best" ] || return 1
    case ",$_best_opts," in
        *,nosuid,*) return 0 ;;
    esac
    return 1
}

downloader() {
    local _dld
    if check_cmd curl; then
        _dld=curl
    elif check_cmd wget; then
        _dld=wget
    else
        _dld='curl or wget'
    fi

    if [ "$1" = --check ]; then
        need_cmd "$_dld"
    elif [ "$_dld" = curl ]; then
        curl -sSfL "$1" -o "$2"
    elif [ "$_dld" = wget ]; then
        wget -q "$1" -O "$2"
    else
        err "no downloader available"
    fi
}

main "$@" || exit 1

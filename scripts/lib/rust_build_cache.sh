#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Shared, process-scoped Rust cache selection. No setup, global configuration,
# target adoption, installation, or build retry is performed here.
# NOLA_RUST_BUILD_CACHE: auto (default), off, mbx/required, sccache (strict).
# NOLA_MBX_BIN optionally selects one executable, never a shell expression.

# Indexing consumes the checked-in ABI header, never the linked Rust products.
# Limit this to Xcode's separate index arena. Normal builds, tests and archives
# must always run Cargo's own dependency verification.
nola_xcode_indexing_only() {
    case "${DERIVED_FILE_DIR:-}" in
        */Index.noindex/Build/Intermediates.noindex/*)
            if [ -n "${NOLA_DEPENDENCY_FILE:-}" ] && [ -n "${SCRIPT_OUTPUT_FILE_0:-}" ]; then
                mkdir -p "$(dirname "$NOLA_DEPENDENCY_FILE")" || return 1
                printf '%s: %s\n' "$(printf '%s' "$SCRIPT_OUTPUT_FILE_0" | sed 's/[\\ #]/\\&/g')" \
                    "$(printf '%s' "$0" | sed 's/[\\ #]/\\&/g')" > "$NOLA_DEPENDENCY_FILE" || return 1
            fi
            printf '%s\n' "Nola: using the checked-in Core header for Xcode indexing."
            return 0
            ;;
        *) return 1 ;;
    esac
}

# Install a Cargo archive without rewriting unchanged output or exposing a
# half-written file to the linker. Only Android's read-only dev linker inputs
# may share Cargo's inode. Other builds get an independent copy.
nola_install_rust_archive() (
    nola_src=$1
    nola_dst=$2
    [ "$nola_src" -ef "$nola_dst" ] && exit 0
    if [ "${3:-}" = link ] && ln -f "$nola_src" "$nola_dst" 2>/dev/null; then
        exit 0
    fi
    if [ -f "$nola_dst" ] && cmp -s "$nola_src" "$nola_dst"; then
        exit 0
    fi
    nola_tmp=$(mktemp "$nola_dst.XXXXXX") || exit 1
    trap 'rm -f "$nola_tmp"' EXIT
    # Use copy-on-write on APFS if available.
    cp -c "$nola_src" "$nola_tmp" 2>/dev/null || cp "$nola_src" "$nola_tmp" || exit 1
    chmod 644 "$nola_tmp" && mv -f "$nola_tmp" "$nola_dst"
)

# Cargo's artifact dep-info tracks the active target's Rust modules and
# include_str!/include_bytes! files, including those outside crates/. Retain
# Cargo's path escaping and merge all slices into one Xcode dependency rule.
nola_write_apple_rust_dependencies() (
    [ -n "${NOLA_DEPENDENCY_FILE:-}" ] || exit 0
    nola_root=$1
    nola_product=$2
    shift 2
    mkdir -p "$(dirname "$NOLA_DEPENDENCY_FILE")" || exit 1
    {
        printf '%s:' "$(printf '%s' "$nola_product" | sed 's/[\\ #]/\\&/g')"
        for nola_info in "$@"; do
            IFS= read -r nola_rule < "$nola_info" || exit 1
            case "$nola_rule" in
                *": "*) printf ' %s' "${nola_rule#*: }" | sed 's/#/\\#/g' ;;
                *) printf 'error: invalid Cargo dependency file: %s\n' "$nola_info" >&2; exit 1 ;;
            esac
        done
        # Cargo does not include package manifests in its .d files.
        printf '%s\n' "$nola_root"/crates/*/Cargo.toml "$nola_root/vendor/tiny_http/Cargo.toml" | \
            sed 's/[\\ #]/\\&/g' | awk '{ printf " %s", $0 }'
        printf '\n'
    } > "$NOLA_DEPENDENCY_FILE"
)

nola_rust_command_path() (
    nola_command=$(command -v "$1" 2>/dev/null) || exit 127
    [ -f "$nola_command" ] && [ -x "$nola_command" ] || exit 127
    case "$nola_command" in
        /*) printf '%s\n' "$nola_command" ;;
        *)
            nola_command_directory=${nola_command%/*}
            [ "$nola_command_directory" != "$nola_command" ] || nola_command_directory=.
            printf '%s/%s\n' "$(cd "$nola_command_directory" && pwd -P)" "${nola_command##*/}"
            ;;
    esac
)

# Bound compiler parallelism without changing profiles, target identity or caches.
# Budget four GiB per Cargo job, capped at four; CLI -j still wins in Cargo.
nola_rust_jobs_for_resources() (
    nola_cpus=${1:-2}
    nola_memory=${2:-0}
    case "$nola_cpus" in ''|*[!0-9]*) nola_cpus=2 ;; esac
    case "$nola_memory" in ''|*[!0-9]*) nola_memory=0 ;; esac
    nola_jobs=4
    [ "$nola_cpus" -ge "$nola_jobs" ] || nola_jobs=$nola_cpus
    if [ "$nola_memory" -gt 0 ]; then
        nola_memory_jobs=$((nola_memory / 4294967296))
        [ "$nola_memory_jobs" -ge "$nola_jobs" ] || nola_jobs=$nola_memory_jobs
    else
        [ "$nola_jobs" -le 2 ] || nola_jobs=2
    fi
    [ "$nola_jobs" -ge 1 ] || nola_jobs=1
    printf '%s\n' "$nola_jobs"
)

nola_rust_build_jobs_init() {
    # Even an explicit empty value belongs to the caller; Cargo validates it.
    [ "${CARGO_BUILD_JOBS+x}" != x ] || return 0
    case "${NOLA_RUST_BUILD_JOBS:-auto}" in
        cargo) return 0 ;;
        auto)
            nola_build_cpus=2
            nola_build_memory=0
            case "$(uname -s 2>/dev/null || /usr/bin/uname -s 2>/dev/null || :)" in
                Darwin)
                    nola_build_cpus=$(sysctl -n hw.logicalcpu 2>/dev/null || /usr/sbin/sysctl -n hw.logicalcpu 2>/dev/null || printf 2)
                    nola_build_memory=$(sysctl -n hw.memsize 2>/dev/null || /usr/sbin/sysctl -n hw.memsize 2>/dev/null || printf 0)
                    ;;
                Linux)
                    nola_build_cpus=$(getconf _NPROCESSORS_ONLN 2>/dev/null || printf 2)
                    nola_build_memory=$(awk '/^MemTotal:/ {printf "%.0f", $2 * 1024}' /proc/meminfo 2>/dev/null || printf 0)
                    # Container memory limits take precedence over host RAM.
                    for nola_limit_file in /sys/fs/cgroup/memory.max /sys/fs/cgroup/memory/memory.limit_in_bytes; do
                        [ -r "$nola_limit_file" ] || continue
                        IFS= read -r nola_memory_limit < "$nola_limit_file" || continue
                        case "$nola_memory_limit" in ''|*[!0-9]*) continue ;; esac
                        if [ "$nola_memory_limit" -gt 0 ] && { [ "${nola_build_memory:-0}" -eq 0 ] || [ "$nola_memory_limit" -lt "$nola_build_memory" ]; }; then
                            nola_build_memory=$nola_memory_limit
                        fi
                    done
                    ;;
            esac
            CARGO_BUILD_JOBS=$(nola_rust_jobs_for_resources "$nola_build_cpus" "$nola_build_memory")
            ;;
        ''|*[!0-9]*|0*)
            printf '%s\n' 'error: NOLA_RUST_BUILD_JOBS must be auto, cargo or a positive integer.' >&2
            return 2 ;;
        *) CARGO_BUILD_JOBS=$NOLA_RUST_BUILD_JOBS ;;
    esac
    export CARGO_BUILD_JOBS
}

# If an earlier mbx session left a symlink to an evicted mbx cache directory,
# direct Cargo / sccache fails with ENOTDIR when creating CARGO_TARGET_DIR.
nola_heal_dangling_mbx_target_symlink() {
    for nola_target_candidate in "${CARGO_TARGET_DIR:-}" "./target"; do
        [ -n "$nola_target_candidate" ] || continue
        if [ -L "$nola_target_candidate" ] && [ ! -e "$nola_target_candidate" ]; then
            case "$(readlink "$nola_target_candidate" 2>/dev/null || true)" in
                */mbx/targets/*) rm -f "$nola_target_candidate" ;;
            esac
        fi
    done
}

# Match NolaCore's minimum OS versions when building outside Xcode. Otherwise
# C dependencies can default to the installed SDK's much newer OS version.
nola_apple_darwin_env_init() {
    case "${1:-}" in
        *-apple-ios|*-apple-ios-sim)
            export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"
            ;;
        *-apple-darwin|"")
            if [ "$(uname -s 2>/dev/null || /usr/bin/uname -s 2>/dev/null || :)" = Darwin ]; then
                export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-15.0}"
            fi
            ;;
    esac
    if [ "${2:-}" = release ]; then
        export CARGO_INCREMENTAL=0
    fi
}

nola_rust_build_cache_init() {
    NOLA_RUST_CARGO_COMMAND=$(nola_rust_command_path "${1:-${CARGO:-cargo}}") || {
        printf '%s\n' 'error: Cargo executable unavailable; set CARGO to an executable path.' >&2
        return 127
    }
    nola_rust_build_jobs_init || return $?
    NOLA_RUST_CACHE_BACKEND=cargo
    NOLA_RUST_CACHE_MBX=
    NOLA_RUST_CACHE_SCCACHE=
    NOLA_RUST_CACHE_MODE=${NOLA_RUST_BUILD_CACHE:-auto}
    case "$NOLA_RUST_CACHE_MODE" in
        auto|off|mbx|required|sccache) ;;
        *) printf 'error: invalid NOLA_RUST_BUILD_CACHE=%s (auto, off, mbx, required, sccache).\n' "$NOLA_RUST_CACHE_MODE" >&2; return 2 ;;
    esac
    if [ "$NOLA_RUST_CACHE_MODE" = off ]; then
        nola_heal_dangling_mbx_target_symlink
        printf '%s\n' 'Nola Rust cache: direct Cargo (repository cache integration disabled).' >&2
        return 0
    fi
    # An explicit empty wrapper is meaningful to Cargo too. Do not replace it
    # or layer another cache over a caller-selected compiler wrapper.
    if [ "${RUSTC_WRAPPER+x}" = x ] || [ "${RUSTC_WORKSPACE_WRAPPER+x}" = x ]; then
        if [ "$NOLA_RUST_CACHE_MODE" != auto ]; then
            printf '%s\n' 'error: required Rust cache conflicts with an explicitly configured Rust compiler wrapper.' >&2
            return 2
        fi
        nola_heal_dangling_mbx_target_symlink
        printf '%s\n' 'Nola Rust cache: direct Cargo (preserving explicit Rust compiler wrapper).' >&2
        return 0
    fi
    # mbx disables Cargo incremental by default. In dev keep nola-app's
    # per-package cache and let sccache handle the other crates if available.
    case "$NOLA_RUST_CACHE_MODE:${2:-}:${NOLA_MBX_BIN+x}" in
        sccache:*|auto:dev:|auto:staticlib:*) nola_prefer_sccache=yes ;;
        *) nola_prefer_sccache=no ;;
    esac
    if [ "$nola_prefer_sccache" = yes ]; then
        if [ "${NOLA_SCCACHE_BIN+x}" = x ]; then
            NOLA_RUST_CACHE_SCCACHE=$(nola_rust_command_path "$NOLA_SCCACHE_BIN") || NOLA_RUST_CACHE_SCCACHE=
        else
            NOLA_RUST_CACHE_SCCACHE=$(nola_rust_command_path sccache) || NOLA_RUST_CACHE_SCCACHE=
            if [ -z "$NOLA_RUST_CACHE_SCCACHE" ] && [ -n "${HOME:-}" ]; then
                for nola_candidate in "$HOME/.local/bin/sccache" "$HOME/.cargo/bin/sccache"; do
                    if [ -f "$nola_candidate" ] && [ -x "$nola_candidate" ]; then
                        NOLA_RUST_CACHE_SCCACHE=$nola_candidate
                        break
                    fi
                done
            fi
        fi
        if [ -n "$NOLA_RUST_CACHE_SCCACHE" ]; then
            NOLA_RUST_CACHE_BACKEND=sccache
            nola_heal_dangling_mbx_target_symlink
            printf 'Nola Rust cache: sccache selected (%s).\n' "$NOLA_RUST_CACHE_SCCACHE" >&2
            return 0
        elif [ "$NOLA_RUST_CACHE_MODE" = sccache ]; then
            printf '%s\n' 'error: required sccache is unavailable; install it or set NOLA_SCCACHE_BIN.' >&2
            return 127
        fi
        if [ "${2:-}" = dev ]; then
            nola_heal_dangling_mbx_target_symlink
            printf '%s\n' 'Nola Rust cache: direct Cargo for incremental development builds.' >&2
            return 0
        fi
    fi
    if [ "${NOLA_MBX_BIN+x}" = x ]; then
        NOLA_RUST_CACHE_MBX=$(nola_rust_command_path "$NOLA_MBX_BIN") || NOLA_RUST_CACHE_MBX=
    else
        NOLA_RUST_CACHE_MBX=$(nola_rust_command_path mbx) || NOLA_RUST_CACHE_MBX=
        # Xcode does not normally inherit an interactive shell's local PATH.
        # These are the official release/Cargo installation locations.
        if [ -z "$NOLA_RUST_CACHE_MBX" ] && [ -n "${HOME:-}" ]; then
            for nola_candidate in "$HOME/.local/bin/mbx" "$HOME/.cargo/bin/mbx"; do
                if [ -f "$nola_candidate" ] && [ -x "$nola_candidate" ]; then
                    NOLA_RUST_CACHE_MBX=$nola_candidate
                    break
                fi
            done
        fi
    fi
    if [ -z "$NOLA_RUST_CACHE_MBX" ]; then
        if [ "$NOLA_RUST_CACHE_MODE" != auto ]; then
            printf '%s\n' 'error: required mbx is unavailable; install it or set NOLA_MBX_BIN.' >&2
            return 127
        fi
        printf '%s\n' 'Nola Rust cache: direct Cargo (mbx unavailable; set NOLA_MBX_BIN to select it).' >&2
        return 0
    fi
    NOLA_RUST_CACHE_BACKEND=mbx
    # Cargo incremental=false alone does not disable mbx's learned private
    # incremental state. Keep the default path shared and bounded; developers
    # can explicitly opt into local incremental work via MBX_* overrides.
    export MBX_LEARNED_INCREMENTAL=${MBX_LEARNED_INCREMENTAL:-false}
    export MBX_EAGER_INCREMENTAL=${MBX_EAGER_INCREMENTAL:-false}
    printf 'Nola Rust cache: mbx wrapper selected (%s); eligible compiler work shares its configured cache.\n' "$NOLA_RUST_CACHE_MBX" >&2
}

nola_rust_cache_wraps_command() (
    case "${1:-}" in +*) shift ;; esac
    nola_subcommand=${1:-}
    for nola_argument in "$@"; do
        case "$nola_argument" in
            --) break ;;
            -h|--help|-V|--version) exit 1 ;;
        esac
    done
    case "$nola_subcommand" in
        build|check|test|run|bench|clippy|rustc|rustdoc|doc|fix) exit 0 ;;
        ndk)
            # cargo ndk -t <abi> --platform <api> -- <cargo subcommand>
            # The first separator belongs to cargo-ndk, not to rustc.
            for nola_argument in "$@"; do
                case "$nola_argument" in
                    --) continue ;;
                    build|check|test|clippy|rustc) exit 0 ;;
                    metadata|-h|--help|-V|--version) exit 1 ;;
                esac
            done
            ;;
    esac
    exit 1
)

# mbx owns and removes its random session directory under TMPDIR. Its Unix
# socket adds a fixed filename/prefix; long XCTest temporary roots can exceed
# macOS sockaddr_un's limit before Cargo starts. Only that mbx child uses the
# short system temp root. Keep caller/direct Cargo environments unchanged.
nola_rust_cache_needs_short_tmpdir() (
    LC_ALL=C
    export LC_ALL
    [ "${#TMPDIR}" -gt 60 ]
)

# A shared compiler cache outlives XCTest's per-run temporary directory.
nola_sccache_tmpdir() {
    case "${TMPDIR:-}" in
        */nola-xctest-run.*)
            nola_guard_tmp=${TMPDIR%/}
            printf '%s\n' "${nola_guard_tmp%/*}" ;;
        *) printf '%s\n' "${TMPDIR:-/tmp}" ;;
    esac
}

nola_rust_target_storage_warning() {
    [ "${NOLA_RUST_TARGET_SIZE_CHECKED:-0}" = 0 ] || return 0
    nola_rust_cache_wraps_command "$@" || return 0
    NOLA_RUST_TARGET_SIZE_CHECKED=1
    # The mbx target budget cannot evict its most-recent target. Surface that
    # blind spot without silently deleting the developer's current binaries.
    case "${CARGO_TARGET_DIR:-}" in /*) ;; *) return 0 ;; esac
    [ -d "$CARGO_TARGET_DIR" ] || return 0
    # Avoid scanning tens of thousands of files in target/ on every incremental build;
    # check at most once every 24h unless NOLA_RUST_TARGET_SIZE_CHECK=1.
    nola_size_stamp="$CARGO_TARGET_DIR/.nola-size-checked"
    if [ "${NOLA_RUST_TARGET_SIZE_CHECK:-0}" != 1 ] && [ -f "$nola_size_stamp" ]; then
        if [ -n "$(find "$nola_size_stamp" -mtime -1 -print 2>/dev/null)" ]; then
            return 0
        fi
    fi
    command -v du >/dev/null 2>&1 || return 0
    nola_target_size=$(du -sk "$CARGO_TARGET_DIR/" 2>/dev/null) || return 0
    touch "$nola_size_stamp" 2>/dev/null || true
    nola_target_size=${nola_target_size%%[!0-9]*}
    [ -n "$nola_target_size" ] || return 0
    if [ "$nola_target_size" -gt 25165824 ]; then
        printf '%s\n' 'warning: Rust target exceeds 24 GiB; mbx may retain the entire newest target. Preview unused integration-test runner cleanup with: python3 scripts/maintain_build_storage.py' >&2
    fi
}

nola_cargo() {
    nola_rust_target_storage_warning "$@"
    if [ "$NOLA_RUST_CACHE_BACKEND" = mbx ] && nola_rust_cache_wraps_command "$@"; then
        if [ -n "${TMPDIR:-}" ] && nola_rust_cache_needs_short_tmpdir; then
            TMPDIR=/tmp CARGO="$NOLA_RUST_CARGO_COMMAND" "$NOLA_RUST_CACHE_MBX" "$@"
        else
            CARGO="$NOLA_RUST_CARGO_COMMAND" "$NOLA_RUST_CACHE_MBX" "$@"
        fi
    elif [ "$NOLA_RUST_CACHE_BACKEND" = sccache ] && nola_rust_cache_wraps_command "$@"; then
        TMPDIR="$(nola_sccache_tmpdir)" RUSTC_WRAPPER="$NOLA_RUST_CACHE_SCCACHE" SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-4G}" "$NOLA_RUST_CARGO_COMMAND" "$@"
    else
        "$NOLA_RUST_CARGO_COMMAND" "$@"
    fi
}

nola_cargo_exec() {
    nola_rust_target_storage_warning "$@"
    if [ "$NOLA_RUST_CACHE_BACKEND" = mbx ] && nola_rust_cache_wraps_command "$@"; then
        if [ -n "${TMPDIR:-}" ] && nola_rust_cache_needs_short_tmpdir; then
            TMPDIR=/tmp CARGO="$NOLA_RUST_CARGO_COMMAND" exec "$NOLA_RUST_CACHE_MBX" "$@"
        else
            CARGO="$NOLA_RUST_CARGO_COMMAND" exec "$NOLA_RUST_CACHE_MBX" "$@"
        fi
    elif [ "$NOLA_RUST_CACHE_BACKEND" = sccache ] && nola_rust_cache_wraps_command "$@"; then
        TMPDIR="$(nola_sccache_tmpdir)" RUSTC_WRAPPER="$NOLA_RUST_CACHE_SCCACHE" SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-4G}" exec "$NOLA_RUST_CARGO_COMMAND" "$@"
    else
        exec "$NOLA_RUST_CARGO_COMMAND" "$@"
    fi
}

# Only invoke in a newly started shell whose PID is the private job's process
# group leader. Verify that fact before starting Cargo or a wrapper. This is
# used by the Xcode phase; it never selects or scans other process groups.
nola_rust_process_group() {
    # macOS ps is privileged and cannot execute in Xcode's script sandbox.
    # The system Perl interpreter invokes getpgrp/getpgid without privileges;
    # query only the current group (0) or a concrete owned child's PID.
    /usr/bin/perl -e '
        @ARGV == 1 && $ARGV[0] =~ /\A(?:0|[1-9][0-9]*)\z/ or exit 2;
        my $group = getpgrp(0 + $ARGV[0]);
        defined($group) && $group > 0 or exit 2;
        print "$group\n";
    ' "${1:-}"
}

nola_cargo_exec_owned_group() {
    nola_owned_group=$(nola_rust_process_group 0) || {
        printf '%s\n' 'error: cannot verify the private Rust build process group.' >&2
        return 2
    }
    if [ "$nola_owned_group" != "$$" ]; then
        printf '%s\n' 'error: Rust build process is not its private group leader; refusing to start Cargo.' >&2
        return 2
    fi
    nola_cargo_exec "$@"
}

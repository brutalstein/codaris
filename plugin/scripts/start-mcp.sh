#!/bin/sh
# Findex plugin MCP bootstrap for macOS and Linux.
# Local, fail-closed, no network downloads or credential access.
# Claude Code and Codex start this from the user's current project directory.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PLUGIN_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

fail() {
    printf 'findex-plugin: %s\n' "$1" >&2
    exit 127
}

canonical_dir() {
    CDPATH= cd -- "$1" 2>/dev/null && pwd -P
}

canonical_file() {
    target="$1"
    dir=$(dirname -- "$target")
    base=$(basename -- "$target")
    cdir=$(canonical_dir "$dir") || return 1
    printf '%s/%s\n' "$cdir" "$base"
}

select_binary() {
    # 1. Explicit absolute override (for development or pinned deployments).
    if [ -n "${FINDEX_BIN:-}" ]; then
        case "$FINDEX_BIN" in
            /*) ;;
            *) fail 'FINDEX_BIN must point to an existing absolute findex binary path.' ;;
        esac
        if [ ! -f "$FINDEX_BIN" ] || [ ! -x "$FINDEX_BIN" ]; then
            fail 'FINDEX_BIN must point to an existing executable findex binary.'
        fi
        if [ "$(basename -- "$FINDEX_BIN")" != "findex" ]; then
            fail 'FINDEX_BIN must name a findex binary.'
        fi
        canonical_file "$FINDEX_BIN" || fail 'Cannot resolve FINDEX_BIN path.'
        return 0
    fi

    # 2. Self-contained release plugin bundle (plugin/bin/findex).
    bundled="$PLUGIN_ROOT/bin/findex"
    if [ -f "$bundled" ] && [ -x "$bundled" ]; then
        canonical_file "$bundled" || fail 'Cannot resolve bundled findex binary.'
        return 0
    fi

    # 3. CLI release archive layout (findex adjacent to plugin/).
    adjacent="$(dirname -- "$PLUGIN_ROOT")/findex"
    if [ -f "$adjacent" ] && [ -x "$adjacent" ]; then
        canonical_file "$adjacent" || fail 'Cannot resolve adjacent findex binary.'
        return 0
    fi

    # 4. Resolve from PATH, refusing any binary inside the untrusted working directory.
    cwd_real=$(pwd -P)
    OLD_IFS=$IFS
    IFS=:
    for dir in ${PATH:-}; do
        [ -n "$dir" ] || continue
        case "$dir" in
            /*) ;;
            *) continue ;;
        esac
        candidate="$dir/findex"
        if [ -f "$candidate" ] && [ -x "$candidate" ]; then
            resolved=$(canonical_file "$candidate") || continue
            case "$resolved" in
                "$cwd_real"/*)
                    IFS=$OLD_IFS
                    fail 'PATH resolved Findex inside the untrusted working repository; install Findex outside this repository or set explicit FINDEX_BIN.'
                    ;;
            esac
            IFS=$OLD_IFS
            printf '%s\n' "$resolved"
            return 0
        fi
    done
    IFS=$OLD_IFS

    fail 'Findex runtime unavailable. Install a verified Findex release, add findex to PATH, or set FINDEX_BIN to its absolute path. No download attempted.'
}

BINARY=$(select_binary)
# No stdout messages: MCP stdio must contain JSON-RPC protocol frames only.
exec "$BINARY" mcp

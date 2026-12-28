#!/bin/sh
# Codaris plugin MCP bootstrap for macOS and Linux.
# Local, fail-closed, no network downloads or credential access.
# Claude Code and Codex start this from the user's current project directory.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PLUGIN_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

fail() {
    printf 'codaris-plugin: %s\n' "$1" >&2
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
    if [ -n "${CODARIS_BIN:-}" ]; then
        case "$CODARIS_BIN" in
            /*) ;;
            *) fail 'CODARIS_BIN must point to an existing absolute codaris binary path.' ;;
        esac
        if [ ! -f "$CODARIS_BIN" ] || [ ! -x "$CODARIS_BIN" ]; then
            fail 'CODARIS_BIN must point to an existing executable codaris binary.'
        fi
        if [ "$(basename -- "$CODARIS_BIN")" != "codaris" ]; then
            fail 'CODARIS_BIN must name a codaris binary.'
        fi
        canonical_file "$CODARIS_BIN" || fail 'Cannot resolve CODARIS_BIN path.'
        return 0
    fi

    # 2. Self-contained release plugin bundle (plugin/bin/codaris).
    bundled="$PLUGIN_ROOT/bin/codaris"
    if [ -f "$bundled" ] && [ -x "$bundled" ]; then
        canonical_file "$bundled" || fail 'Cannot resolve bundled codaris binary.'
        return 0
    fi

    # 3. CLI release archive layout (codaris adjacent to plugin/).
    adjacent="$(dirname -- "$PLUGIN_ROOT")/codaris"
    if [ -f "$adjacent" ] && [ -x "$adjacent" ]; then
        canonical_file "$adjacent" || fail 'Cannot resolve adjacent codaris binary.'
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
        candidate="$dir/codaris"
        if [ -f "$candidate" ] && [ -x "$candidate" ]; then
            resolved=$(canonical_file "$candidate") || continue
            case "$resolved" in
                "$cwd_real"/*)
                    IFS=$OLD_IFS
                    fail 'PATH resolved Codaris inside the untrusted working repository; install Codaris outside this repository or set explicit CODARIS_BIN.'
                    ;;
            esac
            IFS=$OLD_IFS
            printf '%s\n' "$resolved"
            return 0
        fi
    done
    IFS=$OLD_IFS

    fail 'Codaris runtime unavailable. Install a verified Codaris release, add codaris to PATH, or set CODARIS_BIN to its absolute path. No download attempted.'
}

BINARY=$(select_binary)
# No stdout messages: MCP stdio must contain JSON-RPC protocol frames only.
exec "$BINARY" mcp

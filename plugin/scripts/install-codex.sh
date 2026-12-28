#!/bin/sh
# Explicit local Codex plugin installation for macOS and Linux.
# No build, network downloads, model calls, or credential access.
set -eu

BINARY=""
CODEX="codex"

usage() {
    printf 'Usage: %s --binary /abs/path/to/findex [--codex codex]\n' "$0" >&2
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --binary|-b)
            [ $# -ge 2 ] || usage
            BINARY="$2"
            shift 2
            ;;
        --codex)
            [ $# -ge 2 ] || usage
            CODEX="$2"
            shift 2
            ;;
        -h|--help)
            usage
            ;;
        *)
            usage
            ;;
    esac
done

[ -n "$BINARY" ] || usage

case "$BINARY" in
    /*) ;;
    *) printf 'findex-codex: --binary must be an absolute path to findex.\n' >&2; exit 1 ;;
esac

if [ ! -f "$BINARY" ] || [ ! -x "$BINARY" ] || [ "$(basename -- "$BINARY")" != "findex" ]; then
    printf 'findex-codex: --binary must be an existing executable findex binary.\n' >&2
    exit 1
fi

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print tolower($1)}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print tolower($1)}'
    else
        printf 'findex-codex: neither sha256sum nor shasum found.\n' >&2
        exit 1
    fi
}

state_root() {
    if [ -n "${FINDEX_STATE_DIR:-}" ]; then
        printf '%s\n' "$FINDEX_STATE_DIR"
        return 0
    fi
    case "$(uname -s)" in
        Darwin)
            [ -n "${HOME:-}" ] || { printf 'findex-codex: HOME is not set.\n' >&2; exit 1; }
            printf '%s/Library/Application Support/Findex\n' "$HOME"
            ;;
        *)
            if [ -n "${XDG_DATA_HOME:-}" ]; then
                printf '%s/Findex\n' "$XDG_DATA_HOME"
            else
                [ -n "${HOME:-}" ] || { printf 'findex-codex: HOME is not set.\n' >&2; exit 1; }
                printf '%s/.local/share/Findex\n' "$HOME"
            fi
            ;;
    esac
}

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
SOURCE_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd -P)
RUNTIME_DIR_ORIG=$(CDPATH= cd -- "$(dirname -- "$BINARY")" && pwd -P)
RUNTIME="$RUNTIME_DIR_ORIG/$(basename -- "$BINARY")"
STATE=$(state_root)

MARKETPLACE="$STATE/codex-plugin-marketplace"
INSTALLED="$MARKETPLACE/plugin"
mkdir -p "$INSTALLED"
chmod 700 "$STATE" 2>/dev/null || true

DIGEST=$(sha256_file "$RUNTIME")
BOUND_DIR="$STATE/codex-runtimes/$DIGEST"
mkdir -p "$BOUND_DIR"
BOUND_RUNTIME="$BOUND_DIR/findex"

if [ ! -f "$BOUND_RUNTIME" ]; then
    cp "$RUNTIME" "$BOUND_RUNTIME"
    chmod 755 "$BOUND_RUNTIME"
fi

if [ "$(sha256_file "$BOUND_RUNTIME")" != "$DIGEST" ]; then
    printf 'findex-codex: installed runtime SHA-256 mismatch; existing MCP configuration preserved.\n' >&2
    exit 1
fi

# Copy plugin assets (excluding bin/ and .mcp.codex.json).
for item in "$SOURCE_DIR"/* "$SOURCE_DIR"/.*; do
    base=$(basename -- "$item")
    case "$base" in
        .|..|bin|.mcp.codex.json) continue ;;
    esac
    [ -e "$item" ] || continue
    rm -rf "$INSTALLED/$base"
    cp -R "$item" "$INSTALLED/$base"
done

# Escape JSON string safely.
json_escape() {
    printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'
}

BOUND_ESC=$(json_escape "$BOUND_RUNTIME")
cat > "$INSTALLED/.mcp.codex.json" <<EOF
{
  "mcpServers": {
    "findex": {
      "type": "stdio",
      "command": "$BOUND_ESC",
      "args": ["mcp"]
    }
  }
}
EOF

CATALOG_DIR="$MARKETPLACE/.agents/plugins"
mkdir -p "$CATALOG_DIR"
cat > "$CATALOG_DIR/marketplace.json" <<'EOF'
{
  "name": "findex-local",
  "plugins": [
    {
      "name": "findex",
      "source": {
        "source": "local",
        "path": "./plugin"
      },
      "policy": {
        "installation": "AVAILABLE",
        "authentication": "ON_INSTALL"
      },
      "category": "Developer Tools"
    }
  ]
}
EOF

"$CODEX" plugin marketplace add "$MARKETPLACE" --json
"$CODEX" plugin add "findex@findex-local" --json

#!/bin/sh
# Codaris installer for macOS and Linux.
# Downloads a verified GitHub Release archive, validates its SHA-256 checksum
# before extraction, and installs `codaris` plus its bundled plugin locally.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/brutalstein/codaris/main/scripts/install.sh | sh
#   ./scripts/install.sh [--version v0.2.0] [--prefix "$HOME/.local"]
set -eu

REPO="brutalstein/codaris"
VERSION="latest"
PREFIX="${HOME}/.local"

usage() {
    cat >&2 <<'EOF'
Usage: install.sh [--version <tag|latest>] [--prefix <dir>]

Options:
  --version <tag>   Release tag to install (e.g. v0.2.0). Default: latest.
  --prefix <dir>    Installation prefix. Binary goes to <prefix>/bin/codaris,
                    bundled plugin to <prefix>/share/codaris/plugin.
                    Default: ~/.local
EOF
    exit 2
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            [ $# -ge 2 ] || usage
            VERSION="$2"
            shift 2
            ;;
        --prefix)
            [ $# -ge 2 ] || usage
            PREFIX="$2"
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

detect_platform() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Darwin) os_tag="macos" ;;
        Linux)  os_tag="linux" ;;
        *)
            printf 'codaris-install: unsupported OS: %s (use install.ps1 on Windows)\n' "$os" >&2
            exit 1
            ;;
    esac
    case "$arch" in
        x86_64|amd64)   arch_tag="x64" ;;
        arm64|aarch64)  arch_tag="arm64" ;;
        *)
            printf 'codaris-install: unsupported CPU architecture: %s\n' "$arch" >&2
            exit 1
            ;;
    esac
    printf '%s-%s\n' "$os_tag" "$arch_tag"
}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print tolower($1)}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print tolower($1)}'
    else
        printf 'codaris-install: neither sha256sum nor shasum is installed; cannot verify download.\n' >&2
        exit 1
    fi
}

fetch() {
    url="$1"
    dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --retry-delay 2 -o "$dest" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --https-only --tries=3 -O "$dest" "$url"
    else
        printf 'codaris-install: curl or wget is required.\n' >&2
        exit 1
    fi
}

PLATFORM=$(detect_platform)
ARCHIVE="codaris-${PLATFORM}.tar.gz"
CHECKSUM="codaris-${PLATFORM}.sha256"

if [ "$VERSION" = "latest" ]; then
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
    case "$VERSION" in
        v*) ;;
        *) VERSION="v${VERSION}" ;;
    esac
    BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
fi

TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/codaris-install.XXXXXX")
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

printf 'Downloading %s (%s)...\n' "$ARCHIVE" "$VERSION"
fetch "${BASE_URL}/${ARCHIVE}" "${TMP_DIR}/${ARCHIVE}"
fetch "${BASE_URL}/${CHECKSUM}" "${TMP_DIR}/${CHECKSUM}"

EXPECTED=$(awk '{print tolower($1)}' "${TMP_DIR}/${CHECKSUM}" | head -n 1)
ACTUAL=$(sha256_file "${TMP_DIR}/${ARCHIVE}")

if [ -z "$EXPECTED" ] || [ "$EXPECTED" != "$ACTUAL" ]; then
    printf 'codaris-install: SHA-256 verification FAILED!\n  expected: %s\n  actual:   %s\n' "$EXPECTED" "$ACTUAL" >&2
    exit 1
fi
printf 'SHA-256 verified: %s\n' "$ACTUAL"

tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"

BIN_DIR="${PREFIX}/bin"
SHARE_DIR="${PREFIX}/share/codaris"
mkdir -p "$BIN_DIR" "$SHARE_DIR"

# Install atomically so an active MCP session is not corrupted mid-copy.
cp "${TMP_DIR}/codaris/codaris" "${BIN_DIR}/codaris.tmp.$$"
chmod 755 "${BIN_DIR}/codaris.tmp.$$"
mv -f "${BIN_DIR}/codaris.tmp.$$" "${BIN_DIR}/codaris"

if [ -d "${TMP_DIR}/codaris/plugin" ]; then
    rm -rf "${SHARE_DIR}/plugin"
    cp -R "${TMP_DIR}/codaris/plugin" "${SHARE_DIR}/plugin"
fi

printf '\nInstalled %s\n' "$("${BIN_DIR}/codaris" --version)"
printf '  Binary: %s/codaris\n' "$BIN_DIR"
printf '  Plugin: %s/plugin\n' "$SHARE_DIR"

case ":${PATH:-}:" in
    *":${BIN_DIR}:"*) ;;
    *)
        printf '\nAdd %s to your PATH (for example in ~/.zshrc or ~/.bashrc):\n' "$BIN_DIR"
        printf '  export PATH="%s:$PATH"\n' "$BIN_DIR"
        ;;
esac

printf '\nNext steps:\n'
printf '  codaris doctor\n'
printf '  claude plugin marketplace add %s && claude plugin install codaris@codaris-marketplace\n' "$REPO"

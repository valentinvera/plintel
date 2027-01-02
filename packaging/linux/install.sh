#!/bin/sh
set -eu

RELEASE_BASE_URL="https://github.com/valentinvera/plintel/releases/latest/download"

usage() {
  cat <<'EOF'
Usage: install.sh [--help] [--uninstall]

Install Plintel for the current user from the latest release, or from a local
distribution directory when PLINTEL_DIST_DIR is set.

Options:
  --help       Show this help message and exit
  --uninstall  Remove the installed Plintel binary and desktop entry

Environment:
  PLINTEL_DIST_DIR  Read the tarball and SHA256SUMS from this local directory
                    instead of downloading them.

Files installed:
  ~/.local/bin/plintel
  ~/.local/bin/plintel-host
  ${XDG_DATA_HOME:-~/.local/share}/applications/plintel.desktop
EOF
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

UNINSTALL=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --help)
      usage
      exit 0
      ;;
    --uninstall)
      UNINSTALL=1
      ;;
    *)
      printf 'error: unknown argument: %s\n' "$1" >&2
      usage >&2
      exit 1
      ;;
  esac
  shift
done

[ -n "${HOME:-}" ] || die "HOME is not set"

if [ "$(uname -s)" != "Linux" ]; then
  die "Plintel Linux packaging only supports Linux (detected $(uname -s))"
fi

SYSTEM_ARCH=$(uname -m)
case "$SYSTEM_ARCH" in
  x86_64 | amd64)
    ARCH="x86_64"
    ;;
  aarch64 | arm64)
    die "architecture $SYSTEM_ARCH is not supported yet (only x86_64 is supported)"
    ;;
  *)
    die "unsupported architecture: $SYSTEM_ARCH (only x86_64 is supported)"
    ;;
esac

BIN_DIR="$HOME/.local/bin"
BIN_PATH="$BIN_DIR/plintel"
HOST_BIN_PATH="$BIN_DIR/plintel-host"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS_DIR="$DATA_HOME/applications"
DESKTOP_PATH="$APPS_DIR/plintel.desktop"

remove_installed_file() {
  if [ -e "$1" ] || [ -L "$1" ]; then
    rm -f "$1"
    printf 'Removed %s\n' "$1"
  fi
}

if [ "$UNINSTALL" -eq 1 ]; then
  remove_installed_file "$BIN_PATH"
  remove_installed_file "$HOST_BIN_PATH"
  remove_installed_file "$DESKTOP_PATH"
  exit 0
fi

TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/plintel-install.XXXXXX")
cleanup() {
  if [ -n "${TMP_DIR:-}" ] && [ -d "$TMP_DIR" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

if [ -n "${PLINTEL_DIST_DIR:-}" ]; then
  DIST_DIR="${PLINTEL_DIST_DIR%/}"
  [ -d "$DIST_DIR" ] || die "PLINTEL_DIST_DIR is not a directory: $PLINTEL_DIST_DIR"
  SHA_FILE="$DIST_DIR/SHA256SUMS"
  [ -f "$SHA_FILE" ] || die "SHA256SUMS not found in $DIST_DIR"
else
  command -v curl >/dev/null 2>&1 || die "curl is required to download Plintel"
  SHA_FILE="$TMP_DIR/SHA256SUMS"
  curl -fsSL "$RELEASE_BASE_URL/SHA256SUMS" -o "$SHA_FILE" ||
    die "failed to download SHA256SUMS"
fi

TARBALL_NAME=$(
  awk -v pattern="^plintel-.*-${ARCH}-linux\\.tar\\.gz\$" '
    $2 ~ pattern {
      name = $2
      sub(/^\*/, "", name)
      print name
      exit
    }
  ' "$SHA_FILE"
)
[ -n "$TARBALL_NAME" ] || die "could not find an x86_64 Linux tarball in SHA256SUMS"

if [ -n "${PLINTEL_DIST_DIR:-}" ]; then
  TARBALL_PATH="$DIST_DIR/$TARBALL_NAME"
  [ -f "$TARBALL_PATH" ] || die "tarball not found: $TARBALL_PATH"
else
  TARBALL_PATH="$TMP_DIR/$TARBALL_NAME"
  curl -fsSL "$RELEASE_BASE_URL/$TARBALL_NAME" -o "$TARBALL_PATH" ||
    die "failed to download $TARBALL_NAME"
fi

EXPECTED_SHA=$(
  awk -v name="$TARBALL_NAME" '
    {
      file = $2
      sub(/^\*/, "", file)
      if (file == name) {
        print $1
        exit
      }
    }
  ' "$SHA_FILE"
)
[ -n "$EXPECTED_SHA" ] || die "no checksum found for $TARBALL_NAME in SHA256SUMS"

CHECK_FILE="$TMP_DIR/tarball.sha256"
printf '%s  %s\n' "$EXPECTED_SHA" "$TARBALL_NAME" > "$CHECK_FILE"
if ! (cd "$(dirname "$TARBALL_PATH")" && sha256sum -c "$CHECK_FILE"); then
  die "checksum verification failed for $TARBALL_NAME"
fi

EXTRACT_DIR="$TMP_DIR/extract"
mkdir -p "$EXTRACT_DIR"
tar -xzf "$TARBALL_PATH" -C "$EXTRACT_DIR" || die "failed to extract $TARBALL_NAME"

PACKAGE_DIR="$EXTRACT_DIR/${TARBALL_NAME%.tar.gz}"
BIN_SOURCE="$PACKAGE_DIR/plintel"
HOST_BIN_SOURCE="$PACKAGE_DIR/plintel-host"
DESKTOP_SOURCE="$PACKAGE_DIR/plintel.desktop"
[ -f "$BIN_SOURCE" ] || die "tarball is missing plintel"
[ -f "$HOST_BIN_SOURCE" ] || die "tarball is missing plintel-host"
[ -f "$DESKTOP_SOURCE" ] || die "tarball is missing plintel.desktop"

mkdir -p "$BIN_DIR" "$APPS_DIR"
install -m 0755 "$BIN_SOURCE" "$BIN_PATH"
install -m 0755 "$HOST_BIN_SOURCE" "$HOST_BIN_PATH"
install -m 0644 "$DESKTOP_SOURCE" "$DESKTOP_PATH"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
fi

printf 'Installed %s\n' "$BIN_PATH"
printf 'Installed %s\n' "$HOST_BIN_PATH"
printf 'Installed %s\n' "$DESKTOP_PATH"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    printf 'Note: %s is not on your PATH. Add it to your PATH to run plintel directly.\n' "$BIN_DIR"
    ;;
esac

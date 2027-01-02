#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)
cd "$ROOT_DIR"

DIST_DIR="$ROOT_DIR/target/dist"
BINARY="$ROOT_DIR/target/release/plintel"
HOST_BINARY="$ROOT_DIR/target/release/plintel-host"
DESKTOP_FILE="$ROOT_DIR/packaging/linux/plintel.desktop"
INSTALL_SCRIPT="$ROOT_DIR/packaging/linux/install.sh"
LICENSE_NAME="THIRD-PARTY-LICENSES.txt"
LICENSE_FILE="$DIST_DIR/$LICENSE_NAME"

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

fetch_verified() {
  local url=$1 path=$2 sha256=$3
  if [ -f "$path" ] && printf '%s  %s\n' "$sha256" "$path" | sha256sum --check --status; then
    return
  fi
  curl -fsSL --retry 3 "$url" -o "$STAGE_DIR/download"
  printf '%s  %s\n' "$sha256" "$STAGE_DIR/download" | sha256sum --check ||
    die "SHA256 mismatch for $url"
  mv "$STAGE_DIR/download" "$path"
}

build_appimage() {
  local appdir="$STAGE_DIR/Plintel.AppDir"
  local tools="$ROOT_DIR/target/appimage-tools"
  local tool="$tools/appimagetool-x86_64.AppImage"
  local runtime="$tools/runtime-x86_64"

  mkdir -p "$appdir/usr/bin" "$tools"
  install -m 0755 "$BINARY" "$appdir/usr/bin/plintel"
  install -m 0755 "$HOST_BINARY" "$appdir/usr/bin/plintel-host"
  cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
exec "$APPDIR/usr/bin/plintel" "$@"
EOF
  chmod 0755 "$appdir/AppRun"
  install -m 0644 "$DESKTOP_FILE" "$appdir/plintel.desktop"
  printf 'Icon=plintel\n' >> "$appdir/plintel.desktop"
  if [ -s "$LICENSE_FILE" ]; then
    install -m 0644 "$LICENSE_FILE" "$appdir/$LICENSE_NAME"
  fi

  # A grayscale placeholder for the mandatory AppDir icon.
  python3 - "$appdir/plintel.png" <<'PY'
import struct
import sys
import zlib

def chunk(kind, data):
  return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

size = 256
header = struct.pack(">IIBBBBB", size, size, 8, 0, 0, 0, 0)
row = b"\x00" + b"\x80" * size
with open(sys.argv[1], "wb") as icon:
  icon.write(b"\x89PNG\r\n\x1a\n")
  icon.write(chunk(b"IHDR", header))
  icon.write(chunk(b"IDAT", zlib.compress(row * size)))
  icon.write(chunk(b"IEND", b""))
PY
  ln -s plintel.png "$appdir/.DirIcon"

  fetch_verified "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage" \
    "$tool" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
  fetch_verified "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64" \
    "$runtime" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
  chmod 0755 "$tool"
  APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$tool" --runtime-file "$runtime" \
    "$appdir" "$DIST_DIR/Plintel-$VERSION-$TAR_ARCH.AppImage"
}

VERSION=$(
  awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && $1 == "version" {
      value = $3
      gsub(/"/, "", value)
      print value
      exit
    }
  ' Cargo.toml
)
[ -n "$VERSION" ] || die "could not read workspace version from Cargo.toml"

# Single architecture mapping point. Add aarch64 here when it is supported.
case "$(uname -m)" in
  x86_64 | amd64)
    TAR_ARCH="x86_64"
    DEB_ARCH="amd64"
    ;;
  *)
    die "unsupported architecture: $(uname -m) (only x86_64 is supported)"
    ;;
esac

if [ "${PLINTEL_REQUIRE_LICENSES:-0}" = "1" ] && ! command -v cargo-about >/dev/null 2>&1; then
  die "PLINTEL_REQUIRE_LICENSES=1 requires cargo-about"
fi
if [ ! -s "$LICENSE_FILE" ]; then
  if command -v cargo-about >/dev/null 2>&1; then
    "$SCRIPT_DIR/licenses.sh"
  else
    printf 'warning: cargo-about is missing, packaging without third-party licenses\n' >&2
  fi
fi

if [ "${PLINTEL_SKIP_BUILD:-0}" = "1" ] && [ -f "$BINARY" ] && [ -f "$HOST_BINARY" ]; then
  :
else
  cargo build --locked --release -p plintel-app --features desktop
  cargo build --locked --release -p plintel-host
fi
[ -f "$BINARY" ] || die "release binary not found: $BINARY"
[ -f "$HOST_BINARY" ] || die "release binary not found: $HOST_BINARY"

STAGE_DIR=$(mktemp -d "${TMPDIR:-/tmp}/plintel-package.XXXXXX")
cleanup() {
  if [ -n "${STAGE_DIR:-}" ] && [ -d "$STAGE_DIR" ]; then
    rm -rf "$STAGE_DIR"
  fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$DIST_DIR"
find "$DIST_DIR" -mindepth 1 -maxdepth 1 ! -name "$LICENSE_NAME" -exec rm -rf -- {} +

PACKAGE_NAME="plintel-${VERSION}-${TAR_ARCH}-linux"
TARBALL="plintel-${VERSION}-${TAR_ARCH}-linux.tar.gz"
TAR_STAGE="$STAGE_DIR/tar/$PACKAGE_NAME"
mkdir -p "$TAR_STAGE"
install -m 0755 "$BINARY" "$TAR_STAGE/plintel"
install -m 0755 "$HOST_BINARY" "$TAR_STAGE/plintel-host"
install -m 0644 "$DESKTOP_FILE" "$TAR_STAGE/plintel.desktop"
if [ -s "$LICENSE_FILE" ]; then
  install -m 0644 "$LICENSE_FILE" "$TAR_STAGE/$LICENSE_NAME"
fi
tar -C "$STAGE_DIR/tar" -czf "$DIST_DIR/$TARBALL" "$PACKAGE_NAME"

DEB_PACKAGE="plintel_${VERSION}_${DEB_ARCH}.deb"
DEB_STAGE="$STAGE_DIR/deb"
mkdir -p "$DEB_STAGE/DEBIAN" "$DEB_STAGE/usr/bin" "$DEB_STAGE/usr/share/applications"
install -m 0755 "$BINARY" "$DEB_STAGE/usr/bin/plintel"
install -m 0755 "$HOST_BINARY" "$DEB_STAGE/usr/bin/plintel-host"
install -m 0644 "$DESKTOP_FILE" "$DEB_STAGE/usr/share/applications/plintel.desktop"
if [ -s "$LICENSE_FILE" ]; then
  install -Dm 0644 "$LICENSE_FILE" "$DEB_STAGE/usr/share/doc/plintel/$LICENSE_NAME"
fi
cat > "$DEB_STAGE/DEBIAN/control" <<EOF
Package: plintel
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Valentín Vera
Section: devel
Priority: optional
Depends: libc6, libgcc-s1, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, libegl1
Description: Desktop environment for coding agents
EOF
chmod 0644 "$DEB_STAGE/DEBIAN/control"
dpkg-deb --root-owner-group --build "$DEB_STAGE" "$DIST_DIR/$DEB_PACKAGE"

install -m 0755 "$INSTALL_SCRIPT" "$DIST_DIR/install.sh"
install -m 0755 "$SCRIPT_DIR/install-host.sh" "$DIST_DIR/install-host.sh"

if [ "${PLINTEL_APPIMAGE:-0}" = "1" ]; then
  build_appimage
fi

(
  cd "$DIST_DIR"
  sha256sum -- * > "$STAGE_DIR/SHA256SUMS"
  mv "$STAGE_DIR/SHA256SUMS" .
  printf 'Created packages in %s:\n' "$DIST_DIR"
  printf '  %s\n' *
)

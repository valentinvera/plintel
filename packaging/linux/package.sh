#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
ROOT_DIR=$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)
cd "$ROOT_DIR"

DIST_DIR="$ROOT_DIR/target/dist"
BINARY="$ROOT_DIR/target/release/plintel"
DESKTOP_FILE="$ROOT_DIR/packaging/linux/plintel.desktop"
INSTALL_SCRIPT="$ROOT_DIR/packaging/linux/install.sh"

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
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

if [ "${PLINTEL_SKIP_BUILD:-0}" = "1" ] && [ -f "$BINARY" ]; then
  :
else
  cargo build --locked --release -p plintel-app --features desktop
fi
[ -f "$BINARY" ] || die "release binary not found: $BINARY"

STAGE_DIR=$(mktemp -d "${TMPDIR:-/tmp}/plintel-package.XXXXXX")
cleanup() {
  if [ -n "${STAGE_DIR:-}" ] && [ -d "$STAGE_DIR" ]; then
    rm -rf "$STAGE_DIR"
  fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

PACKAGE_NAME="plintel-${VERSION}-${TAR_ARCH}-linux"
TARBALL="plintel-${VERSION}-${TAR_ARCH}-linux.tar.gz"
TAR_STAGE="$STAGE_DIR/tar/$PACKAGE_NAME"
mkdir -p "$TAR_STAGE"
install -m 0755 "$BINARY" "$TAR_STAGE/plintel"
install -m 0644 "$DESKTOP_FILE" "$TAR_STAGE/plintel.desktop"
tar -C "$STAGE_DIR/tar" -czf "$DIST_DIR/$TARBALL" "$PACKAGE_NAME"

DEB_PACKAGE="plintel_${VERSION}_${DEB_ARCH}.deb"
DEB_STAGE="$STAGE_DIR/deb"
mkdir -p "$DEB_STAGE/DEBIAN" "$DEB_STAGE/usr/bin" "$DEB_STAGE/usr/share/applications"
install -m 0755 "$BINARY" "$DEB_STAGE/usr/bin/plintel"
install -m 0644 "$DESKTOP_FILE" "$DEB_STAGE/usr/share/applications/plintel.desktop"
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

(
  cd "$DIST_DIR"
  sha256sum "$TARBALL" "$DEB_PACKAGE" install.sh > SHA256SUMS
)

printf 'Created packages in %s:\n' "$DIST_DIR"
printf '  %s\n' "$TARBALL" "$DEB_PACKAGE" install.sh SHA256SUMS

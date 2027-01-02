#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "$0")/../.."

if ! command -v cargo-about >/dev/null 2>&1; then
  echo "error: cargo-about is required to generate third-party licenses" >&2
  exit 1
fi

mkdir -p target/dist
output=target/dist/THIRD-PARTY-LICENSES.txt
# A failed run must not leave a partial notice for package.sh to reuse.
trap 'rm -f "$output"' EXIT
cargo about generate --workspace --locked --all-features --fail packaging/licenses.hbs -o "$output"
test -s "$output"
{
  printf '\n\nGeist font\n==========\n\n'
  cat assets/fonts/OFL.txt
} >> "$output"
trap - EXIT

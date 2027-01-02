#!/usr/bin/env bash
#
# Build the native `plintel-mobile` core for Android and generate its Kotlin
# UniFFI bindings.
#
# The cross-compiled libraries land in `apps/android/app/src/main/jniLibs/<abi>`
# and the generated bindings in `apps/android/app/src/main/java/uniffi/`.
#
# Usage:
#   tools/build-android-core.sh [--abi x86_64|arm64-v8a|all]
#
# `x86_64` is the default so a local x86_64 emulator works out of the box.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

ANDROID_APP_DIR="${ROOT_DIR}/apps/android/app"
JNI_LIBS_DIR="${ANDROID_APP_DIR}/src/main/jniLibs"
KOTLIN_BINDINGS_DIR="${ANDROID_APP_DIR}/src/main/java"

# The Android API level we build against (the app's minSdk).
MIN_SDK=26

# A single ABI name, or `all` to build every supported ABI.
ABI="x86_64"

usage() {
  echo "Usage: $0 [--abi x86_64|arm64-v8a|all]" >&2
  exit 2
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --abi)
      if [[ $# -lt 2 ]]; then
        usage
      fi
      ABI="$2"
      shift 2
      ;;
    -h|--help)
      usage
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage
      ;;
  esac
done

case "$ABI" in
  x86_64|arm64-v8a|all) ;;
  *)
    echo "error: unsupported ABI '$ABI' (expected x86_64, arm64-v8a or all)" >&2
    exit 2
    ;;
esac

# ---------------------------------------------------------------------------
# Locate the Android SDK and NDK.
# ---------------------------------------------------------------------------

if [[ -z "${ANDROID_HOME:-}" ]]; then
  if [[ -z "${ANDROID_SDK_ROOT:-}" ]]; then
    ANDROID_HOME="${HOME}/Android/Sdk"
  else
    ANDROID_HOME="${ANDROID_SDK_ROOT}"
  fi
fi

if [[ ! -d "${ANDROID_HOME}/ndk" ]]; then
  echo "error: ANDROID_HOME is not set and no NDK directory was found under ${ANDROID_HOME:-<unset>}" >&2
  echo "Set ANDROID_HOME (or ANDROID_SDK_ROOT) to your Android SDK, or install an NDK." >&2
  exit 1
fi

# Prefer the pinned NDK, then fall back to the highest installed version.
preferred_ndk="${ANDROID_HOME}/ndk/27.1.12297006"
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  if [[ -d "${preferred_ndk}" ]]; then
    ANDROID_NDK_HOME="${preferred_ndk}"
  else
    latest_ndk=""
    for candidate in "${ANDROID_HOME}"/ndk/*/; do
      name="$(basename "${candidate%/}")"
      [[ "${name}" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || continue
      if [[ -z "${latest_ndk}" ]] \
        || [[ "$(printf '%s\n%s\n' "${latest_ndk}" "${name}" | sort -V | tail -n 1)" == "${name}" ]]; then
        latest_ndk="${name}"
      fi
    done
    if [[ -n "${latest_ndk}" ]]; then
      ANDROID_NDK_HOME="${ANDROID_HOME}/ndk/${latest_ndk}"
    fi
  fi
fi

if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "${ANDROID_NDK_HOME}" ]]; then
  echo "error: could not locate an Android NDK under ${ANDROID_HOME}/ndk" >&2
  exit 1
fi

export ANDROID_HOME
export ANDROID_NDK_HOME

# The cross-compiled debug artifacts are large; strip debug info so they do not
# bloat the working tree or disk.
export CARGO_PROFILE_DEV_DEBUG=0

echo "Using SDK:    ${ANDROID_HOME}"
echo "Using NDK:    ${ANDROID_NDK_HOME}"
echo "Building ABI: ${ABI}"

# ---------------------------------------------------------------------------
# Cross-compile the native library for the requested ABI(s).
# ---------------------------------------------------------------------------

abis=()
if [[ "${ABI}" == "all" ]]; then
  abis=(arm64-v8a x86_64)
else
  abis=("${ABI}")
fi

built_library=""
for target_abi in "${abis[@]}"; do
  echo
  echo "=> cargo ndk: ${target_abi}"
  cargo ndk \
    -P "${MIN_SDK}" \
    -t "${target_abi}" \
    -o "${JNI_LIBS_DIR}" \
    build --locked -p plintel-mobile --lib
  built_library="${JNI_LIBS_DIR}/${target_abi}/libplintel_mobile.so"
done

# ---------------------------------------------------------------------------
# Generate Kotlin bindings from one of the freshly built libraries. Every ABI
# carries identical UniFFI metadata, so a single source is sufficient.
# ---------------------------------------------------------------------------

echo
echo "=> Generating Kotlin bindings"
cargo run --locked \
  -p plintel-mobile \
  --features bindgen \
  --bin uniffi-bindgen \
  -- generate \
  --library "${built_library}" \
  --language kotlin \
  --out-dir "${KOTLIN_BINDINGS_DIR}" \
  --no-format

echo
echo "Done. Native libraries: ${JNI_LIBS_DIR}"
echo "Kotlin bindings:        ${KOTLIN_BINDINGS_DIR}/uniffi/plintel_mobile/"

# From root; Windows uses PowerShell, JS scripts use portable Bun Shell.
set shell := ["bash", "-uc"]
set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]
set indentation := "  "

default:
  @just --list

dev: dev-desktop

dev-desktop:
  cargo build --locked -p plintel-host
  cargo run --locked -p plintel-app --features desktop

# Build the native library and Kotlin bindings for the emulator or a selected ABI.
android-core abi="x86_64":
  tools/build-android-core.sh --abi {{quote(abi)}}

android-debug abi="x86_64": (android-core abi)
  cd apps/android && ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}" ./gradlew testDebugUnitTest lintDebug assembleDebug -PplintelAbi={{quote(abi)}}

# Debug-signed APK for sideloading on a 64-bit ARM device.
android-apk: (android-core "arm64-v8a")
  cd apps/android && ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}" ./gradlew assembleDebug -PplintelAbi=arm64-v8a
  @echo "apps/android/app/build/outputs/apk/debug/app-debug.apk"

install:
  bun install --frozen-lockfile

# Lefthook pre-commit (Ultracite + rustfmt on staged files) and commit-msg (commitlint). Needs .git.
hooks:
  bun run hooks

check: fmt-check check-rust lint

check-rust:
  cargo check --locked --all-targets

# Separate: requires native dependencies; check-rust is headless only.
check-desktop:
  cargo check --locked -p plintel-app --features desktop

test: test-rust test-desktop

test-rust:
  cargo test --locked

# Separate: requires native dependencies; runs GPUI tests (e.g. selection) behind the desktop feature.
test-desktop:
  cargo test --locked -p plintel-ui --features desktop

fmt:
  cargo fmt --all
  bun run fmt

fmt-check:
  cargo fmt --all -- --check
  bun run fmt:check

lint:
  cargo clippy --locked --all-targets -- -D warnings
  bun run lint

build:
  cargo build --locked -p plintel-app --features desktop

package-linux:
  bash packaging/linux/package.sh

# Requires cargo-deny 0.22.3. 0BSD and MPL-2.0 are allowed after the 13/11/2026 review; do not widen the allowlist further without another review.
audit:
  cargo deny --locked check
  bun audit

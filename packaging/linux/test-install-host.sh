#!/usr/bin/env bash
set -euo pipefail

installer=$(cd "$(dirname "$0")" && pwd)/install-host.sh
root=$(mktemp -d /tmp/plintel-host-test.XXXXXX)
trap 'rm -rf "$root"' EXIT
cd "$root"
export HOME="$root/home" TMPDIR="$root"
export XDG_CONFIG_HOME="$HOME/config" XDG_DATA_HOME="$HOME/data" XDG_RUNTIME_DIR="$root/run"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$root/run/bus"
export PLINTEL_DIST_DIR="$root/dist" PATH="$root/mock:/usr/bin:/bin"
unset FNM_DIR NVM_DIR
pkg=plintel-0.1.0-x86_64-linux
license=THIRD-PARTY-LICENSES.txt
projects="$HOME/test projects"
unit="$HOME/units/plintel-host-test.service"
mkdir -p "$HOME" "$pkg" dist mock "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

package() {
  tar -czf "dist/$pkg.tar.gz" "$pkg"
  (cd dist && sha256sum "$pkg.tar.gz" > SHA256SUMS)
}

options=(
  --bin-dir "$HOME/bin" --data-dir "$HOME/licenses" --config-dir "$HOME/state"
  --projects-dir "$projects" --systemd-dir "$HOME/units" --service-name plintel-host-test
  --port 17420 --max-sessions 3 --pair-label laptop
)
offline() {
  "$installer" "${options[@]}" --skip-adapters --skip-tailscale-check --no-linger --no-systemd "$@"
}

# Even a regression in the offline flags cannot reach the user manager.
cat > mock/record <<'EOF'
#!/bin/sh
echo "${0##*/} $*" >> "$HOME/calls"
case "${0##*/} $*" in
  'tailscale ip -4') echo 100.64.1.2 ;;
  'systemctl --user is-active'*) test -f "$HOME/active" ;;
  'systemctl --user enable --now'*) touch "$HOME/active" ;;
esac
EOF
chmod +x mock/record
for command in loginctl systemctl tailscale curl bun; do
  ln -s record "mock/$command"
done

"$installer" --help >/dev/null
touch "$pkg/plintel" "$pkg/plintel.desktop"
package
if offline >missing 2>&1; then fail 'accepted desktop-only archive'; fi
grep -Fq 'missing plintel-host' missing || fail 'missing host diagnostic'

cat > "$pkg/plintel-host" <<'EOF'
#!/bin/sh
set -eu
case "$1" in
  --version) echo 'plintel-host 0.1.0' ;;
  serve) exit 0 ;;
  pair)
    [ "$2" = --label ] && [ "$3" = laptop ] && [ "$4" = --config-dir ] || exit 1
    touch "$5/host.json"
    echo pair >> "$HOME/pairs"
    echo "stub-token-$(wc -l < "$HOME/pairs")"
    ;;
  *) exit 1 ;;
esac
EOF
echo 'stub license' > "$pkg/$license"
package
echo tampered >> "dist/$pkg.tar.gz"
if offline >bad 2>&1; then fail 'accepted bad checksum'; fi
grep -Fq 'checksum verification failed' bad
package
for args in '--port 0' '--port 65536' '--port abc' '--max-sessions 0' '--max-sessions -1' '--service-name ../bad'; do
  read -ra invalid <<< "$args"
  if offline "${invalid[@]}" >/dev/null 2>&1; then fail "accepted $args"; fi
done

first=$(offline)
[[ -x "$HOME/bin/plintel-host" && -d "$projects" && -f "$unit" ]]
[[ $(stat -c %a "$HOME/state") == 700 ]]
[[ $(stat -c %a "$HOME/bin/plintel-host") == 755 ]]
[[ $(stat -c %a "$HOME/licenses/$license") == 644 ]]
cmp "$pkg/$license" "$HOME/licenses/$license"
[[ -z $(find "$HOME" \( -name plintel -type f -o -name '*.desktop' \) -print) ]]
for value in '--also-tailscale' '--port 17420' '--max-sessions 3' 'MemoryMax=3200M' 'PATH='; do
  grep -Fq -- "$value" "$unit" || fail "missing $value"
done
if grep -Fq 'stub-token' "$unit"; then fail 'token in service'; fi
[[ $(grep -Fc 'stub-token' <<< "$first") == 1 && $first == *stub-token-1* ]]
[[ $first == *127.0.0.1:17420* && $first != *ws://* ]]
if command -v systemd-analyze >/dev/null; then
  systemd-analyze --user verify "$unit"
fi
touch "$projects/keep"
second=$(offline)
[[ $second != *stub-token* ]]
third=$(offline --pair)
[[ $third == *stub-token-2* ]]
offline --uninstall
[[ ! -e "$HOME/bin/plintel-host" && ! -e "$HOME/licenses/$license" && ! -e "$unit" ]]
[[ -f "$projects/keep" && -f "$HOME/state/host.json" && ! -e "$HOME/calls" ]]

# Exercise activation and updates with fake commands and an external Node.
mkdir "$HOME/node22"
printf '#!/bin/sh\necho v22.1.0\n' > "$HOME/node22/node"
chmod +x "$HOME/node22/node"
export PATH="$HOME/node22:$PATH"
active=$("$installer" "${options[@]}")
[[ $active == *100.64.1.2:17420* && $active != *stub-token* ]]
grep -Fq "PATH=$HOME/node22:$HOME/bin:" "$unit"
grep -Fxq 'bun add -g @agentclientprotocol/codex-acp@2.18.0 @agentclientprotocol/claude-agent-acp@0.120.1' "$HOME/calls"
grep -Fxq 'systemctl --user enable --now plintel-host-test.service' "$HOME/calls"
grep -Fq 'http://127.0.0.1:17420/health' "$HOME/calls"
"$installer" "${options[@]}" >/dev/null
grep -Fxq 'systemctl --user restart plintel-host-test.service' "$HOME/calls"
"$installer" "${options[@]}" --uninstall
grep -Fxq 'systemctl --user disable --now plintel-host-test.service' "$HOME/calls"
echo 'Headless installer tests passed'

#!/bin/sh
set -eu

RELEASE_BASE_URL="${PLINTEL_RELEASE_BASE_URL:-https://github.com/valentinvera/plintel/releases/latest/download}"
LICENSE=THIRD-PARTY-LICENSES.txt

usage() {
  cat <<'EOF'
Usage: install-host.sh [OPTIONS]

Install the headless Plintel host on Ubuntu Server 24.04 x86_64 as your
regular user. Requires tar, sha256sum, curl and a systemd user session.
Connect Tailscale first. Install and authenticate agent CLIs separately.

VPS example:
  curl -fsSL https://github.com/valentinvera/plintel/releases/latest/download/install-host.sh | sh -s -- --pair-label vps

Options:
  --help                 Show this help and exit
  --uninstall            Disable and remove the service, binary and license
                         Keep projects, configuration, adapters and linger
  --port PORT            Loopback and Tailscale port (1..65535, default 7420)
  --max-sessions N       Positive session limit (default 3 for a 4 GB VPS)
  --projects-dir PATH    Project root (default $HOME/projects)
  --config-dir PATH      Host state (default $XDG_CONFIG_HOME/plintel, mode 700)
  --bin-dir PATH         Executables (default $HOME/.local/bin)
  --data-dir PATH        License directory (default $XDG_DATA_HOME/plintel)
  --systemd-dir PATH     Unit directory (default $XDG_CONFIG_HOME/systemd/user)
  --service-name NAME    Unit name without .service (default plintel-host)
  --pair                 Generate another token even if host.json exists
  --pair-label NAME      Client label (default short hostname or vps)
  --skip-adapters        Skip Bun, Node.js, adapter setup and agent checks
  --skip-tailscale-check Skip preflight and show the loopback address
  --no-linger            Skip loginctl enable-linger
  --no-systemd           Write and verify the unit when possible, or remove it
                         on uninstall. Skip linger, systemctl and health checks.

Use absolute paths. Repeat custom paths and service name on uninstall.
For activation, the unit directory must be on the user manager's search path.
Use --no-systemd for a staging directory. Pairing still runs on first setup.
Save the token when printed and enter the host:port in Plintel's Add host.

Environment:
  HOME                    Required home directory
  XDG_CONFIG_HOME         Defaults to $HOME/.config
  XDG_DATA_HOME           Defaults to $HOME/.local/share
  PLINTEL_DIST_DIR        Local SHA256SUMS and tarball, overrides downloads
  PLINTEL_RELEASE_BASE_URL  Download base, defaults to
    https://github.com/valentinvera/plintel/releases/latest/download
  PATH, FNM_DIR, NVM_DIR  Executable and Node.js search locations
  TMPDIR                  Temporary staging directory (default /tmp)

Installed files:
  <bin-dir>/plintel-host
  <data-dir>/THIRD-PARTY-LICENSES.txt (when packaged)
  <systemd-dir>/<service-name>.service
  <config-dir>/host.json (host identity and token hashes)

Installs Bun if missing (requires bash and unzip), then globally installs
codex-acp 2.18.0 and claude-agent-acp 0.120.1 with Bun. Both need Node.js
22+ at runtime. OpenCode speaks ACP directly.
EOF
}

die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}

# Paths are interpolated into systemd directives and quoted shell examples.
check_path() {
  case "$1" in
    / | *[!a-zA-Z0-9_./+@,\ -]* | *' ') die "unsupported path: $1 (use a simple absolute directory)" ;;
    /*) ;;
    *) die "expected an absolute path: $1" ;;
  esac
}

positive() {
  case "$1" in
    '' | *[!0-9]*) return 1 ;;
  esac
  [ "$1" -gt 0 ] 2>/dev/null
}

port=7420
sessions=3
projects="${HOME:-}/projects"
config="${XDG_CONFIG_HOME:-${HOME:-}/.config}/plintel"
bin="${HOME:-}/.local/bin"
data="${XDG_DATA_HOME:-${HOME:-}/.local/share}/plintel"
units="${XDG_CONFIG_HOME:-${HOME:-}/.config}/systemd/user"
name=plintel-host
label=$(hostname -s 2>/dev/null || printf vps)
uninstall=0
pair=0
adapters=1
check_tailscale=1
linger=1
systemd=1

while [ "$#" -gt 0 ]; do
  case "$1" in
    --help) usage; exit 0 ;;
    --uninstall) uninstall=1 ;;
    --pair) pair=1 ;;
    --skip-adapters) adapters=0 ;;
    --skip-tailscale-check) check_tailscale=0 ;;
    --no-linger) linger=0 ;;
    --no-systemd) systemd=0 ;;
    *)
      [ -n "${2:-}" ] || die "unknown option or missing value: $1"
      case "$1" in
        --port) port=$2 ;;
        --max-sessions) sessions=$2 ;;
        --projects-dir) projects=$2 ;;
        --config-dir) config=$2 ;;
        --bin-dir) bin=$2 ;;
        --data-dir) data=$2 ;;
        --systemd-dir) units=$2 ;;
        --service-name) name=$2 ;;
        --pair-label) label=$2 ;;
        *) die "unknown option: $1" ;;
      esac
      shift
      ;;
  esac
  shift
done

[ -n "${HOME:-}" ] || die "HOME is not set"
[ "$(uname -s)" = Linux ] || die "only Linux is supported"
case "$(uname -m)" in
  x86_64 | amd64) ;;
  *) die "only x86_64 is supported" ;;
esac
if ! positive "$port" || [ "$port" -gt 65535 ]; then
  die "--port must be an integer from 1 to 65535"
fi
positive "$sessions" || die "--max-sessions must be a positive integer"
case "$name" in
  [!a-zA-Z0-9]* | *[!a-zA-Z0-9_.-]*) die "invalid --service-name" ;;
esac
for dir in "$HOME" "$projects" "$config" "$bin" "$data" "$units"; do
  check_path "$dir"
done
host="$bin/plintel-host"
service="$name.service"
unit="$units/$service"

if [ "$uninstall" = 1 ]; then
  if [ "$systemd" = 1 ] && systemctl --user show-environment >/dev/null 2>&1; then
    if [ -f "$unit" ] || systemctl --user is-active --quiet "$service"; then
      systemctl --user disable --now "$service"
    fi
    rm -f "$unit"
    systemctl --user daemon-reload
  else
    rm -f "$unit"
  fi
  rm -f "$host" "$data/$LICENSE"
  printf 'Kept projects in %s and configuration in %s. Delete these manually if unwanted (host.json holds identity and token hashes).\n' "$projects" "$config"
  exit 0
fi

address=127.0.0.1
if [ "$check_tailscale" = 1 ]; then
  command -v tailscale >/dev/null 2>&1 ||
    die "install Tailscale: curl -fsSL https://tailscale.com/install.sh | sh  then run: sudo tailscale up"
  tailscale status >/dev/null 2>&1 || die "connect Tailscale: sudo tailscale up"
  address=$(tailscale ip -4 2>/dev/null || true)
  printf '%s\n' "$address" | grep -Eq '^([0-9]{1,3}\.){3}[0-9]{1,3}$' ||
    die "no Tailscale IPv4 address. Run: sudo tailscale up"
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/plintel-host.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

fetch() {
  if [ -n "${PLINTEL_DIST_DIR:-}" ]; then
    cp -- "$PLINTEL_DIST_DIR/$1" "$tmp/$1" || die "cannot read $1 from PLINTEL_DIST_DIR"
  else
    curl -fsSL "$RELEASE_BASE_URL/$1" -o "$tmp/$1" || die "failed to download $1 with curl"
  fi
}

fetch SHA256SUMS
archive=$(awk '{sub(/^\*/, "", $2)} $2 ~ /^plintel-[[:alnum:].+_-]+-x86_64-linux\.tar\.gz$/ {print $2; exit}' "$tmp/SHA256SUMS")
[ -n "$archive" ] || die "no x86_64 Linux tarball in SHA256SUMS"
fetch "$archive"
digest=$(awk -v file="$archive" '{sub(/^\*/, "", $2)} $2 == file {print $1; exit}' "$tmp/SHA256SUMS")
(cd "$tmp" && printf '%s  %s\n' "$digest" "$archive" | sha256sum -c -) ||
  die "checksum verification failed for $archive"

pkg=${archive%.tar.gz}
tar -tzf "$tmp/$archive" > "$tmp/members"
grep -Fxq "$pkg/plintel-host" "$tmp/members" ||
  die "$archive is missing plintel-host. Choose a newer release that includes the headless host."
set -- "$pkg/plintel-host"
if grep -Fxq "$pkg/$LICENSE" "$tmp/members"; then
  set -- "$@" "$pkg/$LICENSE"
fi
tar -xzf "$tmp/$archive" -C "$tmp" --no-recursion -- "$@"

service_path="$bin:$HOME/.opencode/bin:$HOME/.bun/bin:$HOME/.cargo/bin:$HOME/.local/share/fnm/aliases/default/bin:$HOME/.volta/bin:$HOME/.local/share/mise/shims:$HOME/.npm-global/bin:/usr/local/bin:/usr/bin:/bin"

find_node() (
  dirs="$PATH:${FNM_DIR:+$FNM_DIR/aliases/default/bin}:$HOME/.local/share/fnm/aliases/default/bin:${NVM_DIR:+$NVM_DIR/current/bin}:$HOME/.volta/bin:$HOME/.local/share/mise/shims:/usr/local/bin:/usr/bin"
  IFS=:
  set -f
  for dir in $dirs; do
    [ -n "$dir" ] || continue
    [ -x "$dir/node" ] || continue
    version=$(timeout 2 "$dir/node" --version 2>/dev/null) || continue
    version=${version#v}
    major=${version%%.*}
    if positive "$major" && [ "$major" -ge 22 ]; then
      cd "$dir" && pwd
      exit
    fi
  done
  exit 1
)

report_agent() {
  if location=$(PATH="$PATH:$HOME/.local/bin:$service_path" command -v "$1"); then
    printf '%s installed at %s\n' "$1" "$location"
  else
    printf '%s missing. Install with: %s\n' "$1" "$2"
  fi
}

if [ "$adapters" = 1 ]; then
  if ! command -v bun >/dev/null 2>&1 && [ ! -x "$HOME/.bun/bin/bun" ]; then
    for tool in curl bash unzip; do
      command -v "$tool" >/dev/null 2>&1 || die "$tool is required to install Bun"
    done
    curl -fsSL https://bun.sh/install -o "$tmp/install-bun"
    bash "$tmp/install-bun" </dev/null
  fi
  PATH="$PATH:$HOME/.bun/bin"
  bun add -g @agentclientprotocol/codex-acp@2.18.0 @agentclientprotocol/claude-agent-acp@0.120.1
  if node_dir=$(find_node); then
    check_path "$node_dir"
    case ":$service_path:" in
      *":$node_dir:"*) ;;
      *) service_path="$node_dir:$service_path" ;;
    esac
  else
    printf '%s\n' 'Warning: codex-acp and claude-agent-acp require Node.js 22+ at runtime. OpenCode does not.' \
      'Install with: curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash - && sudo apt-get install -y nodejs' >&2
  fi
  report_agent opencode 'curl -fsSL https://opencode.ai/install | bash'
  report_agent codex 'bun add -g @openai/codex'
  report_agent claude 'curl -fsSL https://claude.ai/install.sh | bash'
fi

mkdir -p "$projects" "$config" "$bin" "$data" "$units"
chmod 700 "$config"
[ -f "$config/host.json" ] || pair=1
install -m 0755 "$tmp/$pkg/plintel-host" "$host"
if [ -f "$tmp/$pkg/$LICENSE" ]; then
  install -m 0644 "$tmp/$pkg/$LICENSE" "$data/$LICENSE"
fi

cat > "$tmp/$service" <<EOF
[Unit]
Description=Plintel headless host
After=network-online.target tailscaled.service
Wants=network-online.target

[Service]
Type=simple
ExecStart="$host" serve --also-tailscale --port $port --max-sessions $sessions --projects-dir "$projects" --config-dir "$config"
WorkingDirectory=$projects
Environment="PATH=$service_path"
Restart=on-failure
RestartSec=3
TimeoutStopSec=15
KillSignal=SIGTERM
KillMode=mixed
MemoryHigh=2560M
MemoryMax=3200M
NoNewPrivileges=yes

[Install]
WantedBy=default.target
EOF
install -m 0644 "$tmp/$service" "$unit"
printf 'Installed %s and %s\n' "$host" "$unit"
if [ "$systemd" = 0 ]; then
  if command -v systemd-analyze >/dev/null 2>&1; then
    XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-$tmp}" systemd-analyze --user verify "$unit"
  fi
  cat "$unit"
else
  command -v curl >/dev/null 2>&1 || die "curl is required for the health check"
  if [ "$linger" = 1 ]; then
    loginctl enable-linger "$(id -un)" ||
      printf "To keep running after logout, run: sudo loginctl enable-linger %s\n" "$(id -un)" >&2
  fi
  systemctl --user daemon-reload
  if systemctl --user is-active --quiet "$service"; then
    systemctl --user enable "$service"
    systemctl --user restart "$service"
  else
    systemctl --user enable --now "$service"
  fi
  deadline=$(($(date +%s) + 10))
  until curl -fsS --noproxy '*' --max-time 1 "http://127.0.0.1:$port/health" >/dev/null 2>&1; do
    [ "$(date +%s)" -lt "$deadline" ] ||
      die "health check failed. See journalctl --user -u $service -f and rerun with --pair if needed"
    sleep 1
  done
fi

printf 'Add host: %s:%s\n' "$address" "$port"
if [ "$check_tailscale" = 0 ]; then
  printf 'For remote access use the connected Tailscale IPv4 (tailscale ip -4) with port %s.\n' "$port"
fi
if [ "$pair" = 1 ]; then
  "$host" pair --label "$label" --config-dir "$config"
fi
printf 'Status: systemctl --user status %s\nLogs: journalctl --user -u %s -f\n' "$service" "$service"
printf "Another token: '%s' pair --config-dir '%s'\n" "$host" "$config"

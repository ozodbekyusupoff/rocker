#!/bin/sh
# Installs or updates Rocker: one file, and one line that starts your apps after a reboot.
set -eu
say() { printf '%s\n' "$*"; }
stop() { say "Not installed: $*" >&2; exit 1; }
[ "$(uname -s)" = Linux ] || stop "Rocker runs on Linux servers. On a Mac or Windows PC it needs a Linux machine."
[ "$(id -u)" = 0 ] || stop "run it with sudo."
case "$(uname -m)" in x86_64|amd64) a=x86_64 ;; aarch64|arm64) a=aarch64 ;; *) stop "no version for $(uname -m) yet." ;; esac
[ -e /sys/fs/cgroup/cgroup.controllers ] || stop "this system still uses cgroups v1. Rocker needs v2."
need=""
for c in ip:iproute2 iptables:iptables tar:tar curl:curl; do command -v "${c%%:*}" >/dev/null || need="$need ${c#*:}"; done
[ -z "$need" ] || stop "please install these packages first:$need"

from=${ROCKER_FROM:-https://github.com/ozodbekyusupoff/rocker/releases/latest/download}
dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
curl -fsSL -o "$dir/rocker-linux-$a" "$from/rocker-linux-$a"
curl -fsSL -o "$dir/sums" "$from/SHA256SUMS"
(cd "$dir" && grep " rocker-linux-$a\$" sums | sha256sum -c - >/dev/null) || stop "the download is damaged."
install -m 755 "$dir/rocker-linux-$a" /usr/local/bin/rocker.new
# Running apps keep their old copy until they restart.
mv -f /usr/local/bin/rocker.new /usr/local/bin/rocker

if [ -d /run/systemd/system ]; then
  cat >/etc/systemd/system/rocker.service <<'U'
[Unit]
Description=Start Rocker apps after boot
Wants=network-online.target
After=network-online.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/local/bin/rocker boot

[Install]
WantedBy=multi-user.target
U
  systemctl daemon-reload
  systemctl enable -q rocker
elif command -v rc-update >/dev/null; then
  cat >/etc/init.d/rocker <<'U'
#!/sbin/openrc-run
description="Start Rocker apps after boot"
depend() { need net cgroups; }
start() { ebegin "Starting Rocker apps"; /usr/local/bin/rocker boot; eend $?; }
U
  chmod 755 /etc/init.d/rocker
  rc-update -q add rocker default
fi
say "$(rocker version) is ready. Nothing runs in the background until you start an app:"
say ""
say "  sudo rocker run -d -p 8080:80 --sleep 10m nginx"
say "  sudo rocker ui"

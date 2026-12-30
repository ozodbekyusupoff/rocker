#!/bin/sh
# Runs the same five apps with Docker, then with Rocker, on an otherwise quiet machine.
# Needs root, both programs and their images. Usage: ./bench.sh docker | rocker
set -eu
apps="web pg kv memos git"
start() { # program, extra options for apps
  $1 run -d --name web $2 -p 18001:80 nginx:alpine
  $1 run -d --name pg $2 -e POSTGRES_PASSWORD=bench -p 18002:5432 postgres:17-alpine
  $1 run -d --name kv $2 -p 18003:6379 valkey/valkey:8-alpine
  $1 run -d --name memos $2 -p 18004:5230 neosmemo/memos:stable
  $1 run -d --name git $2 -p 18005:3000 gitea/gitea:1
}
pss() { t=0; for p in $(pgrep -f "$1"); do n=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup" 2>/dev/null || true); t=$((t + ${n:-0})); done; echo "$1: $((t / 1024)) MB in $(pgrep -f "$1" | wc -l) processes"; }
# What "docker stats" counts: all memory of the group without file cache that is not in use.
group() { awk -v c="$(cat "$1/memory.current")" '$1=="inactive_file"{print c-$2}' "$1/memory.stat"; }
sum() { t=0; for g in "$@"; do t=$((t + $(group "$g"))); done; echo "apps: $((t / 1048576)) MB"; }
ask() { curl -s -o /dev/null -m 30 -w '%{time_total}\n' "http://127.0.0.1:$1/" | awk '{printf "%.1f ", $1*1000}'; }
awake() { for p in 18001 18004 18005; do ask $p >/dev/null; for _ in 1 2 3 4 5 6 7 8 9; do ask $p; done | tr ' ' '\n' | sort -n | sed -n 6p | sed "s/^/awake, port $p, median ms: /"; done; }
echo 3 >/proc/sys/vm/drop_caches
case $1 in
docker)
  start docker "" >/dev/null; sleep 25; awake; sleep 5
  for p in '^dockerd' '^(/usr/bin/)?containerd ' '^/usr/bin/containerd-shim' '^/usr/bin/docker-proxy'; do pss "$p"; done
  sum $(for a in $apps; do echo "/sys/fs/cgroup/docker/$(docker inspect -f '{{.Id}}' $a)"; done)
  docker rm -f $apps >/dev/null ;;
rocker)
  start rocker "" >/dev/null; sleep 25; awake; sleep 5
  pss '^/proc/self/exe __keep'; sum $(for a in $apps; do echo /sys/fs/cgroup/rocker/$a; done)
  for a in $apps; do rocker sleep $a 5s; done
  sleep 14; rocker ps
  sum $(for a in $apps; do echo /sys/fs/cgroup/rocker/$a; done); pss '^/proc/self/exe __keep'
  cat /sys/fs/cgroup/rocker/*/memory.swap.current | awk '{t+=$1}END{printf "swap: %d MB\n", t/1048576}'
  for p in 18001 18004 18005; do printf "asleep, port $p, first answer ms: "; ask $p; echo; done
  sleep 14; echo again; for p in 18001 18004 18005; do printf "asleep, port $p, first answer ms: "; ask $p; echo; done
  for a in $apps; do rocker rm -f --data $a >/dev/null; done ;;
esac

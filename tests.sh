#!/bin/sh
# Runs real apps on a real Linux machine. Needs root, internet and an otherwise unused Rocker.
# Usage: sudo ./tests.sh path/to/rocker
R=${1:-rocker}; fails=0
ok() { if eval "$2"; then echo "ok    $1"; else echo "FAIL  $1"; fails=$((fails+1)); fi; }
get() { curl -s -m 20 -o /dev/null -w '%{http_code}' "$1"; }
state() { $R ps | awk -v n="$1" '$1==n{print $2}'; }
until_state() { for _ in $(seq 1 60); do [ "$(state "$1")" = "$2" ] && return 0; sleep 0.5; done; return 1; }
for a in t-web t-db t-exit t-oom t-bad; do $R rm -f --data $a >/dev/null 2>&1; done

ok "runs a command and passes its exit code" '[ "$($R run --rm --name t-exit alpine echo hello)" = hello ]; $R run --rm --name t-exit alpine sh -c "exit 7"; [ $? = 7 ]'
ok "pipes end quietly, outside and inside" '$R help | head -1 >/dev/null && $R run --rm --name t-exit alpine grep -q "SigIgn:.*0000000000000000" /proc/self/status'
ok "starts a web server" '$R run -d --name t-web -p 18080:80 -v t-web-data:/data --sleep 5s nginx:alpine >/dev/null && [ "$(get http://127.0.0.1:18080/)" = 200 ]'
ok "refuses a used port" '! $R run -d --name t-bad -p 18080:80 nginx:alpine 2>/dev/null && [ -z "$(state t-bad)" ]'
ok "reaches the internet and other apps by name" '$R run --rm --name t-exit alpine sh -c "wget -q -O /dev/null http://t-web/ && wget -q -O /dev/null https://example.com"'
ok "falls asleep" 'until_state t-web sleeping'
ok "wakes for a visitor" '[ "$(get http://127.0.0.1:18080/)" = 200 ] && [ "$(state t-web)" = running ]'
ok "falls asleep again" 'until_state t-web sleeping'
ok "wakes for another app" '$R run --rm --name t-exit alpine wget -q -O /dev/null http://t-web/'
ok "cannot touch the machine" '$R run --rm --name t-exit alpine sh -c "! mount -t tmpfs x /mnt 2>/dev/null && ! echo 1 2>/dev/null >/proc/sys/kernel/sysrq && ! unshare -U true 2>/dev/null && ! mknod /x b 8 0 2>/dev/null && grep -q \"Seccomp:.*2\" /proc/self/status && grep -q \"NoNewPrivs:.*1\" /proc/self/status"'
ok "save and undo bring files and data back" '$R exec t-web sh -c "echo one >/data/f; echo one >/etc/mine; rm /etc/motd" && $R save t-web >/dev/null && $R exec t-web sh -c "echo two >/data/f; rm /etc/mine; echo x >/etc/motd" && $R undo t-web && [ "$($R exec t-web cat /data/f /etc/mine | tr -d "\n")" = oneone ] && ! $R exec t-web test -e /etc/motd'
ok "undo can be undone" '$R undo t-web && [ "$($R exec t-web cat /data/f)" = two ]'
ok "a bad update goes back by itself" 'sed -i "s|library/nginx:alpine|library/alpine:latest|" /var/lib/rocker/apps/t-web/app.json; o=$($R update t-web 2>&1); { echo "$o" | grep -q "old one is running again" || { echo "$o"; false; }; } && [ "$(get http://127.0.0.1:18080/)" = 200 ] && [ "$($R exec t-web cat /data/f)" = two ]; r=$?; sed -i "s|library/alpine:latest|library/nginx:alpine|" /var/lib/rocker/apps/t-web/app.json; [ $r = 0 ]'
# A stand-in for ssh: keeps what was sent, so the same machine can play the other one.
box=$(mktemp -d); printf '#!/bin/sh\necho "$@" >%s/args; cat >%s/app\n' "$box" "$box" >"$box/ssh"; chmod +x "$box/ssh"
ok "moves to another machine with its data" 'PATH="$box:$PATH" $R move t-web root@other >/dev/null && [ "$(cat $box/args)" = "root@other sudo rocker receive t-web" ] && [ "$(state t-web)" = stopped ] && $R rm --data t-web && $R receive t-web <$box/app 2>/dev/null && [ "$($R exec t-web cat /data/f)" = two ] && [ "$(get http://127.0.0.1:18080/)" = 200 ]'
rm -rf "$box"
ok "memory limit is explained" '$R run -d --restart no --name t-oom --memory 20m alpine sh -c "head -c 200m /dev/zero | tail" >/dev/null; until_state t-oom broken; $R why t-oom | grep -q "more memory than its limit"'
ok "crash is tried again" '$R rm -f t-oom >/dev/null; $R run -d --name t-oom alpine sh -c "sleep 1; exit 3" >/dev/null; until_state t-oom restarting'
ok "a killed keeper leaves an app that starts again" 'kill -9 "$(cat /run/rocker/t-web.pid)"; sleep 0.3; $R start t-web && [ "$(get http://127.0.0.1:18080/)" = 200 ]'
ok "stop ends everything" '$R stop t-web && [ "$(state t-web)" = stopped ] && [ ! -e /sys/fs/cgroup/rocker/t-web ] && [ "$(get http://127.0.0.1:18080/)" = 000 ]'
ok "rm keeps the data, rm --data does not" '$R rm t-web | grep -q t-web-data && [ -d /var/lib/rocker/volumes/t-web-data ] && $R run -d --name t-web -v t-web-data:/data nginx:alpine >/dev/null && $R rm -f --data t-web && [ ! -d /var/lib/rocker/volumes/t-web-data ]'
$R rm -f --data t-oom >/dev/null
ok "nothing is left running" '! pgrep -f __keep >/dev/null && ! grep -q /var/lib/rocker/apps /proc/mounts'
echo; [ $fails = 0 ] && echo "All good." || { echo "$fails failed."; exit 1; }

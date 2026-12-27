#!/bin/bash
# A real server library on our runtime, with real clients:  real.sh HYPER_SERVER LIBALLOC DEBUG
# HYPER_SERVER is the example of that name, LIBALLOC is project 1's liballoc.so, and DEBUG is project 2's debugger.
set -euo pipefail
server=$1 liballoc=$2 debug=$3 port=${PORT:-18080} url=http://127.0.0.1:${PORT:-18080}
work=$(mktemp -d ~/cloud-build/runtime-real.XXXX) pid=
trap '[ -z "$pid" ] || kill "$pid" 2>/dev/null; rm -rf "$work"' EXIT
fail() { echo "FAILED: $*"; exit 1; }
ulimit -n "$(ulimit -Hn)" # 10,000 connections need as many open files
head -c 1G /dev/urandom >"$work/large"
head -c 5M /dev/urandom >"$work/middle"
sum() { sha256sum "$1" | cut -d' ' -f1; }
large=$(sum "$work/large") middle=$(sum "$work/middle")

start() { # with these variables for the server
    env "$@" "$server" "$work" "$port" >"$work/log" 2>&1 &
    pid=$!
    for _ in $(seq 100); do curl -s "$url/" >/dev/null && return; sleep 0.05; done
    fail "the server doesn't answer: $(cat "$work/log")"
}
stop() { kill "$pid"; wait "$pid" 2>/dev/null || true; pid=; }
files() { ls "/proc/$pid/fd" | wc -l; }
ticks() { awk '{ print $14 + $15 }' "/proc/$pid/stat"; } # processor time in 1/100 seconds

downloads() {
    [ "$(curl -sf "$url/file/large" | sha256sum | cut -d' ' -f1)" = "$large" ] || fail "1 GiB arrived differently"
    echo "1 GiB arrived"
    # 200 at once, and each must have the right sum
    right=$(seq 200 | xargs -P 200 -I{} sh -c "curl -sf $url/file/middle | sha256sum" | grep -c "$middle") || true
    [ "$right" = 200 ] || fail "only $right of 200 downloads were right"
    echo "200 downloads at once arrived"
}

start
before=$(files)
downloads
[ "$(curl -sf --limit-rate 3M "$url/file/middle" | sha256sum | cut -d' ' -f1)" = "$middle" ] || fail "slow download"
echo "a slow client got everything"
for _ in $(seq 20); do
    curl -s --limit-rate 20M "$url/file/large" >/dev/null & client=$!
    sleep 0.05
    kill -9 $client; wait $client 2>/dev/null || true
done
curl -sf "$url/" >/dev/null || fail "no answer after clients were killed"
echo "20 clients were killed in the middle, and the server goes on"

# The threads that read the files end after ten seconds without work. That would be measured as well.
for _ in $(seq 150); do [ "$(ls "/proc/$pid/task" | wc -l)" -le $(($(nproc) + 1)) ] && break; sleep 0.1; done
[ "$(ls "/proc/$pid/task" | wc -l)" -le $(($(nproc) + 1)) ] || fail "threads without work don't end"
for count in 1000 10000; do
    python3 - "$port" "$count" "$work/ready" <<'P' &
import os, socket, sys, time
port, count, ready = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
question = b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"
def answer(s):
    text = b""
    while not text.endswith(b"by hand.\n"):
        part = s.recv(1000)
        assert part, "the server hung up"
        text += part
all = [socket.create_connection(("127.0.0.1", port)) for _ in range(count)]
for round in range(2):
    for s in all: s.sendall(question)
    for s in all: answer(s)
open(ready, "w").close()
time.sleep(14) # longer than the 11 seconds that we watch
for s in all: s.sendall(question)
for s in all: answer(s)
P
    client=$!
    until [ -e "$work/ready" ]; do kill -0 $client 2>/dev/null || fail "$count connections: the client gave up"; sleep 0.1; done
    rm "$work/ready"
    sleep 1
    from=$(ticks); sleep 10; used=$(($(ticks) - from))
    echo "$count open connections: $((used * 10)) ms of processor time in 10 idle seconds, $(awk '/VmRSS/ { print $2 }' "/proc/$pid/status") KiB of memory"
    [ "$used" -le 1 ] || fail "an idle server must be quiet"
    wait $client || fail "the connections didn't survive"
done
for _ in $(seq 50); do [ "$(files)" -le "$before" ] && break; sleep 0.1; done
[ "$(files)" -le "$before" ] || fail "$(files) open files are left, and there were $before"
echo "no open files are left"

# Project 2's debugger looks at the busy server, and lets go again.
seq 400 | xargs -P 50 -I{} sh -c "curl -sf $url/file/middle | sha256sum" >"$work/sums" & clients=$!
sleep 0.3
{ for n in $(seq "$(ls "/proc/$pid/task" | wc -l)"); do echo "thread $n"; echo backtrace; done; echo detach; } |
    "$debug" -p "$pid" >"$work/debug" 2>&1 || fail "the debugger: $(tail -3 "$work/debug")"
wait $clients || true
[ "$(grep -c "$middle" "$work/sums")" = 400 ] || fail "the debugger has disturbed the downloads"
workers=$(grep -cE '^#.*scheduler.*Worker.*work' "$work/debug") || true # without debug information, names look strange
[ "$workers" -ge 1 ] || fail "no worker in the backtraces: $(head -30 "$work/debug")"
echo "the debugger saw $workers workers, and 400 downloads went on"
stop

# And everything on project 1's allocator.
start LD_PRELOAD="$liballoc"
grep -q liballoc.so "/proc/$pid/maps" || fail "it isn't running on our allocator"
downloads
stop
echo "the same on our own allocator"

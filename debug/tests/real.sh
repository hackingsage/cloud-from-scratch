#!/bin/bash
# A program that we didn't write: mimalloc's stress test, with many threads.  real.sh DEBUG MIMALLOC_SOURCE
set -euo pipefail
debug=$(readlink -f "$1") source=$(readlink -f "$2") build=$2/debug-build
cmake -S "$source" -B "$build" -DCMAKE_BUILD_TYPE=RelWithDebInfo >/dev/null
cmake --build "$build" -j"$(nproc)" --target mimalloc-test-stress >/dev/null
stress=$build/mimalloc-test-stress
work=$(mktemp -d) && trap 'rm -rf "$work"; kill -9 $pid 2>/dev/null || true' EXIT
pid=

# 1. Fifty stops in the middle of it, with a look at every thread, and then it must still finish its work.
{
    echo "break mi_free_block_mt"; echo run
    for _ in $(seq 49); do echo threads; echo backtrace; echo continue; done
    echo "delete 1"; echo continue
} | "$debug" "$stress" 8 50 10 >"$work/stops" 2>"$work/errors" || { tail "$work/errors"; exit 1; }
stops=$(grep -c 'stopped at breakpoint 1: mi_free_block_mt (' "$work/stops")
echo "stopped $stops times in mi_free_block_mt"
[ "$stops" = 50 ] && grep -q 'exited with code 0' "$work/stops" || { tail -20 "$work/stops" "$work/errors"; exit 1; }
! grep -E '^error: |panicked' "$work/errors" || exit 1 # the stress test prints statistics there, too

# 2. The same moment, seen by both debuggers: the program stands still, and each looks at all threads in turn.
"$stress" 16 100 500 >/dev/null 2>&1 &
pid=$!
sleep 0.7
kill -STOP $pid
sleep 0.1
count=$(ls /proc/$pid/task | wc -l)
for n in $(seq "$count"); do echo "thread $n"; echo backtrace; done | "$debug" -p $pid >"$work/ours" 2>"$work/errors"
grep -q '^State:.*T' /proc/$pid/status || { echo "it doesn't stand still any more"; exit 1; }
cat >"$work/ask.py" <<'P'
import gdb, os
gdb.execute("set debuginfod enabled off")
for t in sorted(gdb.selected_inferior().threads(), key=lambda t: t.ptid[1]):
    t.switch()
    f, all = gdb.newest_frame(), []
    while f is not None:
        sal = f.find_sal()
        all.append("%s %s:%d" % (f.name(), os.path.basename(sal.symtab.filename), sal.line) if sal.line else "?")
        f = f.older()
    print("GDB:", " < ".join(all))
P
gdb -q -nx -batch -x "$work/ask.py" -p $pid 2>/dev/null | sed -n 's/^GDB: //p' >"$work/theirs"
kill -CONT $pid
wait $pid && echo "it finished its work" && pid=

python3 - "$work/ours" "$work/theirs" <<'P'
import re, sys
ours, now = [], None
for line in open(sys.argv[1]):
    if line.startswith("thread "):
        now = []
        ours.append(now)
    m = re.match(r"#\d+ +(\w+).*? at ([^ :]+:\d+)$", line)
    if line.startswith("#"):
        now.append(f"{m[1]} {m[2]}" if m else "?")
theirs = [line.strip().split(" < ") for line in open(sys.argv[2])]
assert len(ours) == len(theirs) > 0, (len(ours), len(theirs))
# Real functions must be the same, in the same order. For inlined ones, GCC sometimes gives no address, and both guess.
real = {"thread_entry", "stress", "mi_free", "main", "test_stress", "_mi_malloc_generic", "_mi_page_free_collect", "?"}
frames = 0
for a, b in zip(ours, theirs):
    frames += len(b)
    a, b = ([f.split(" ")[0] for f in x if f.split(" ")[0] in real] for x in (a, b))
    # A thread that's just being started has no rules for its caller. Then ours says so and stops, and GDB guesses.
    if a != b and a != ["?"]:
        print("ours:  ", " < ".join(a), "\ntheirs:", " < ".join(b))
        sys.exit(1)
print(f"{len(theirs)} threads with {frames} frames have the same callers as in GDB")
P

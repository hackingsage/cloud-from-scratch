#!/bin/bash
# Puts one mistake at a time into a copy of the allocator, and checks that the tests notice:  plant.sh WORK_FOLDER [NAME...]
set -uo pipefail
here=$(cd "$(dirname "$0")/.." && pwd) work=$1; shift
names=${*:-none $(cd "$here/tests/planted" && ls -- *.patch | sed 's/\.patch$//')}
missed=0
for name in $names; do
    rm -rf "$work" && mkdir -p "$work" && cp -r "$here" "$work/alloc" || exit 1
    # `none` comes first: if the tests fail without a mistake, catching one means nothing
    [ "$name" = none ] || (cd "$work/alloc" && git apply "$here/tests/planted/$name.patch") || exit 1
    caught=
    for target in test-real tsan; do
        SEEDS=4 timeout -k 5 100 make -C "$work/alloc" OUT="$work/out" "$target" >"$work/log" 2>&1
        code=$?
        [ $code = 0 ] && continue
        if grep -q 'error:' "$work/log"; then echo "$name: doesn't compile"; grep 'error:' "$work/log"; exit 1; fi
        caught="$target: $(grep -vE '^mkdir|^make: [EL]|^cc |ok$|^seq |^/|^SCALE' "$work/log" | head -2 | tr -s ' \n' ' ' | cut -c1-150)"
        [ $code = 124 ] && caught="$target: still running after 100 seconds. $caught"
        break
    done
    if [ "$name" = none ]; then
        [ -z "$caught" ] || { echo "fails without a mistake  ($caught)"; exit 1; }
        echo "passes  without a mistake"
    elif [ -n "$caught" ]; then echo "caught  $name  ($caught)"; else echo "MISSED  $name"; missed=1; fi
    if pgrep -f "$work/out/" >/dev/null; then # a test that hangs must not disturb the next one
        echo "        stopping what it left running"; pkill -9 -f "$work/out/"; sleep 1
    fi
done
exit $missed

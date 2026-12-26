#!/bin/bash
# Puts one mistake at a time into a copy of the debugger, and checks that the tests notice:  plant.sh WORK_FOLDER [NAME...]
set -uo pipefail
here=$(cd "$(dirname "$0")/.." && pwd) work=$1; shift
names=${*:-none $(cd "$here/tests/planted" && ls -- *.patch | sed 's/\.patch$//')}
export CARGO_TARGET_DIR=$work/target CARGO_TERM_COLOR=never
missed=0
mkdir -p "$work"
for name in $names; do
    rm -rf "$work/repo" && mkdir -p "$work/repo" && cp -r "$here" "$work/repo/debug" && cp -r "$here/../alloc" "$work/repo/alloc" || exit 1
    # `none` comes first: if the tests fail without a mistake, catching one means nothing
    [ "$name" = none ] || (cd "$work/repo/debug" && git apply "$here/tests/planted/$name.patch") || exit 1
    find "$work/repo/debug/src" -name '*.rs' -exec touch {} + # the copy keeps old times, and cargo would build nothing
    (cd "$work/repo/debug" && timeout -k 5 240 cargo test >"$work/log" 2>&1)
    code=$?
    if grep -q '^error\[' "$work/log" || grep -q 'could not compile' "$work/log"; then echo "$name: doesn't compile"; grep -A5 '^error' "$work/log" | head; exit 1; fi
    who=$(grep -oE '^test [a-z_]+ \.\.\. FAILED' "$work/log" | sed 's/^test //; s/ \.\.\. FAILED//' | tr '\n' ' ')
    [ $code = 124 ] && who="still running after 4 minutes. $who"
    if [ "$name" = none ]; then
        [ $code = 0 ] || { echo "fails without a mistake: $who"; exit 1; }
        echo "passes  without a mistake"
    elif [ $code != 0 ]; then echo "caught  $name  ($who)"; else echo "MISSED  $name"; missed=1; fi
    pkill -9 -f "$work/target/tmp/" 2>/dev/null
done
exit $missed

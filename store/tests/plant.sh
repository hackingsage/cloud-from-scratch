#!/bin/bash
# Puts one mistake at a time into a copy of the store. The test that's named in the patch must notice:  plant.sh WORK_FOLDER [NAME...]
set -uo pipefail
here=$(cd "$(dirname "$0")/.." && pwd) work=$1; shift
names=${*:-none $(cd "$here/tests/planted" && ls -- *.patch | sed 's/\.patch$//')}
export CARGO_TERM_COLOR=never
missed=0
mkdir -p "$work"
STORE_TMP=$(mktemp -d /dev/shm/store.XXXX) && export STORE_TMP # no real disk: a virtual one may stand still for half a minute
trap 'rm -rf "$STORE_TMP"' EXIT
for name in $names; do
    rm -rf "$work/store" "$work/runtime" && cp -r "$here" "$here/../runtime" "$work" && cd "$work/store" || exit 1
    # `none` comes first: if the tests fail without a mistake, catching one means nothing
    [ "$name" = none ] || git apply "$here/tests/planted/$name.patch" || exit 1
    find . -name '*.rs' -exec touch {} + # the copy keeps old times, and cargo would build nothing
    code=0
    CARGO_TARGET_DIR=$work/target timeout -k 5 1500 cargo test --release --no-fail-fast >"$work/log" 2>&1 || code=$?
    [ $code -lt 124 ] || { echo "$name: a test without a time limit hangs"; missed=1; }
    if grep -aqE '^error(\[|: could not compile)' "$work/log"; then echo "$name: doesn't compile"; grep -aA5 '^error' "$work/log" | head; exit 1; fi
    # failed, panicked before the whole program was aborted, or hung until `within` ended it
    who=$({ grep -aoE '^test [a-z_:]+ \.\.\. FAILED' "$work/log" | cut -d' ' -f2; grep -aoE "^thread '[a-z_:]+'" "$work/log" | cut -d"'" -f2
        grep -aoE '^[a-z_:]+ HANGS' "$work/log" | cut -d' ' -f1; } | sed 's/.*:://' | sort -u | tr '\n' ' ')
    if [ "$name" = none ]; then
        [ $code = 0 ] || { echo "fails without a mistake: $who"; exit 1; }
        echo "passes  without a mistake"
        continue
    fi
    right=$(sed -n '1s/^caught by: //p' "$here/tests/planted/$name.patch")
    case " $who" in
    *" $right "*) echo "caught  $name  ($who)" ;;
    *) echo "MISSED  $name  (by $right; failed: $who)"; missed=1 ;;
    esac
done
exit $missed

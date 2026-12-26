#!/bin/bash
# Programs that we didn't write, with our allocator:  real.sh LIBRARY WORK_FOLDER
set -euo pipefail
lib=$(readlink -f "$1") work=$2 repo=$(cd "$(dirname "$0")/../.." && pwd)
rm -rf "$work" && mkdir -p "$work" && cd "$work"

ours() { # ours NAME COMMAND...: runs it with our allocator, and checks that it was really in use
    local name=$1; shift
    if ! LD_PRELOAD=$lib ALLOC_STATS=1 "$@" >"$name.out" 2>"$name.err"; then
        echo "$name: failed"; tail -n 20 -- "$name.out" "$name.err"; exit 1
    fi
    grep -E '^alloc: peak [0-9]+ KiB mapped' "$name.err" | tail -1 | sed "s/^/$(printf %-14s "$name")/" ||
        { echo "$name: our allocator wasn't in use"; exit 1; }
}

# PYTHONMALLOC=malloc switches off Python's own allocator, which would hide most of the work from ours.
export PYTHONMALLOC=malloc
ours python python3 -c 'print(sum(len(str(i)) for i in range(1000000)))'
# Its tests start more Pythons and check what those print, so our line would break them.
tests="test_json test_dict test_list test_re test_threading"
failures() { grep -E '^(FAIL|ERROR): |^test_[a-z]+ (failed|crashed)' "$1" | sort; }
if ! LD_PRELOAD=$lib python3 -m test $tests >python-tests.out 2>&1; then
    # Is it us? Some Pythons fail a test of their own, for instance because of what else is installed.
    python3 -m test $tests >python-plain.out 2>&1 || true
    if [ -z "$(failures python-tests.out)" ] || [ "$(failures python-tests.out)" != "$(failures python-plain.out)" ]; then
        tail -n 40 python-tests.out; echo "without our allocator:"; failures python-plain.out; exit 1
    fi
    echo "these fail without our allocator too:"; failures python-plain.out
fi
sed -n 's/^Total tests:/python tests /p' python-tests.out

ours git-clone git clone -q --no-local "$repo" clone
ours git-fsck git -C clone fsck --full
ours git-gc git -C clone gc -q
[ "$(git -C clone rev-parse HEAD)" = "$(git -C "$repo" rev-parse HEAD)" ]

ours sqlite sqlite3 test.db "
    create table t(id integer primary key, name text, size int);
    with recursive n(i) as (select 1 union all select i + 1 from n where i < 500000)
        insert into t select i, 'name ' || (i * 7919 % 500000), i % 1000 from n;
    create index by_name on t(name, size);
    select count(*), sum(size) from (select * from t order by name);
    pragma integrity_check;"
[ "$(cat sqlite.out)" = $'500000|249750000\nok' ] || { echo "sqlite: wrong answer"; cat sqlite.out; exit 1; }

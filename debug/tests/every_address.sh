#!/bin/bash
# Functions and lines of every instruction in a program, compared with GDB.  every_address.sh WHERE PROGRAM
set -euo pipefail
work=$(mktemp -d) && trap 'rm -rf "$work"' EXIT
objdump -d --no-show-raw-insn -j .text "$2" | sed -n 's/^ *\([0-9a-f]*\):\t.*/\1/p' >"$work/addresses"
"$1" "$2" <"$work/addresses" >"$work/ours"
cat >"$work/ask.py" <<P
import gdb, os
for a in open("$work/addresses"):
    pc = int(a, 16)
    names, block = [], None
    try:
        block = gdb.block_for_pc(pc)
    except RuntimeError:
        pass
    while block is not None and not block.is_global and not block.is_static:
        if block.function:
            names.append(block.function.name)
            f = block.function
        block = block.superblock
    sal = gdb.find_pc_line(pc)
    print("GDB: %x %s %s" % (pc, "%s:%d" % (os.path.basename(sal.symtab.filename), sal.line) if sal.symtab and sal.line else "?", "<".join(names)))
P
gdb -q -nx -batch -x "$work/ask.py" "$2" 2>/dev/null | sed -n 's/^GDB: //p' >"$work/theirs"
python3 - "$work/ours" "$work/theirs" <<'P'
import sys
a, b = ([l.split(" ", 2) for l in open(f)] for f in sys.argv[1:])
assert len(a) == len(b) > 100, (len(a), len(b))
known = [(x, y) for x, y in zip(a, b) if y[2].strip()]
functions = sum(x[2] != y[2] for x, y in known) * 100 / len(known)
lines = sum(x[1] != y[1] for x, y in known) * 100 / len(known)
# GCC gives some inlined functions no address at all. GDB and we guess differently there: see `functions_at` in lines.rs.
print(f"{len(known)} addresses: the function is different from GDB in {functions:.1f}%, and the line in {lines:.1f}%")
sys.exit(functions > 4 or lines > 0.5)
P

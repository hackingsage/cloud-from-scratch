#!/bin/bash
# The library must load in older systems too, such as the ones in container images:  old-libc.sh LIBRARY
set -euo pipefail
lib=$(readlink -f "$1")
newest=$(objdump -T "$lib" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)
echo "newest symbol needed: $newest"
[ "$(printf '%s\nGLIBC_2.34\n' "$newest" | sort -V | tail -1)" = GLIBC_2.34 ]

# label=disable: SELinux would keep the container from reading a file in the home folder
said=$(podman run --rm --security-opt label=disable -v "$lib:/liballoc.so:ro" -e LD_PRELOAD=/liballoc.so -e ALLOC_STATS=1 \
    docker.io/library/debian:12 perl -e 'my %h = map { $_ => "x" x $_ } 1..2000; print "ok\n"' 2>&1)
echo "$said"
grep -qx ok <<<"$said" && grep -q '^alloc: peak' <<<"$said"

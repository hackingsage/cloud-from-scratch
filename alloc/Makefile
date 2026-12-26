# make          both allocators, as libraries for LD_PRELOAD
# make plant    do the tests notice when we break the allocator?
# make tsan     the thread tests again, watched by ThreadSanitizer
# make real     Python, Git, SQLite and an old Debian use it
# make test     the tests, one property at a time, then random programs
OUT ?= $(HOME)/cloud-build/alloc
CFLAGS = -std=gnu11 -D_GNU_SOURCE -O2 -g -Wall -Wextra -Werror -fPIC -fno-builtin -fvisibility=hidden -ftls-model=initial-exec -pthread
SEEDS ?= 20
CALLS ?= 1000000
SHELL = /bin/bash

REAL = alloc.c segment.c stats.c

all: $(OUT)/libsimple.so $(OUT)/liballoc.so $(OUT)/bench $(OUT)/holes
test: test-simple test-real

$(OUT)/libsimple.so: simple.c api.h | $(OUT)
	$(CC) $(CFLAGS) -shared -o $@ simple.c

$(OUT)/liballoc.so: $(REAL) api.h internal.h | $(OUT)
	$(CC) $(CFLAGS) -shared -o $@ $(REAL)

$(OUT)/bench $(OUT)/holes: $(OUT)/%: bench/%.c | $(OUT)
	$(CC) $(CFLAGS) -o $@ $<

$(OUT)/%-real: tests/%.c $(REAL) tests/test.h api.h internal.h | $(OUT)
	$(CC) $(CFLAGS) -DALLOC_PREFIXED -DREAL -o $@ $< $(REAL)

$(OUT)/%-tsan: tests/%.c $(REAL) tests/test.h api.h internal.h | $(OUT)
	$(CC) $(CFLAGS) -fsanitize=thread -DALLOC_PREFIXED -DREAL -o $@ $< $(REAL)

$(OUT)/%-simple: tests/%.c simple.c tests/test.h api.h | $(OUT)
	$(CC) $(CFLAGS) -DALLOC_PREFIXED -o $@ $< simple.c

test-simple: $(OUT)/unit-simple $(OUT)/random-simple
	$(OUT)/unit-simple
	seq $(SEEDS) | xargs -P 4 -I{} $(OUT)/random-simple {} $(CALLS)

test-real: $(OUT)/unit-real $(OUT)/random-real $(OUT)/threads-real
	$(OUT)/unit-real
	seq $(SEEDS) | xargs -P 4 -I{} $(OUT)/random-real {} $(CALLS)
	$(OUT)/threads-real

tsan: $(OUT)/threads-tsan
	SCALE=10 $(OUT)/threads-tsan

real: $(OUT)/liballoc.so
	bash tests/real.sh $< $(OUT)/real
	bash tests/old-libc.sh $<

plant:
	bash tests/plant.sh $(OUT)-plant

$(OUT):
	mkdir -p $@

clean:
	rm -rf $(OUT)

.PHONY: all test test-simple test-real tsan real plant clean
.DELETE_ON_ERROR:

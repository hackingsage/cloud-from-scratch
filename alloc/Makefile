# make          both allocators, as libraries for LD_PRELOAD
# make test     the tests, one property at a time, then random programs
OUT ?= $(HOME)/cloud-build/alloc
CFLAGS = -std=gnu11 -O2 -g -Wall -Wextra -Werror -fPIC -fno-builtin -fvisibility=hidden -ftls-model=initial-exec -pthread
SEEDS ?= 20
CALLS ?= 1000000
SHELL = /bin/bash

all: $(OUT)/libsimple.so
test: test-simple

$(OUT)/libsimple.so: simple.c api.h | $(OUT)
	$(CC) $(CFLAGS) -shared -o $@ simple.c

$(OUT)/%-simple: tests/%.c simple.c tests/test.h api.h | $(OUT)
	$(CC) $(CFLAGS) -DALLOC_PREFIXED -o $@ $< simple.c

test-simple: $(OUT)/unit-simple $(OUT)/random-simple
	$(OUT)/unit-simple
	seq $(SEEDS) | xargs -P 4 -I{} $(OUT)/random-simple {} $(CALLS)

$(OUT):
	mkdir -p $@

clean:
	rm -rf $(OUT)

.PHONY: all test test-simple clean
.DELETE_ON_ERROR:

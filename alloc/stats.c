// ALLOC_STATS=1 prints one line when the program ends.
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "internal.h"

static bool wanted;

__attribute__((constructor)) static void start(void) {
    const char *value = getenv("ALLOC_STATS");
    wanted = value && !strcmp(value, "1");
}

static char *put(char *at, const char *text) {
    size_t n = strlen(text);
    memcpy(at, text, n);
    return at + n;
}

static char *put_kib(char *at, size_t bytes) { // no printf: it could allocate while we count
    char digits[24], *d = digits + sizeof digits - 1;
    size_t kib = bytes / 1024;
    *d = 0;
    do *--d = '0' + kib % 10;
    while (kib /= 10);
    return put(put(at, d), " KiB");
}

__attribute__((destructor)) static void finish(void) {
    if (!wanted) return;
    struct totals t = segments_count();
    char line[256], *at = line;
    at = put_kib(put(at, "alloc: peak "), t.peak);
    at = put_kib(put(at, " mapped, "), t.in_blocks);
    at = put_kib(put(at, " in blocks at exit, "), t.mapped - t.in_blocks);
    at = put_kib(put(at, " held but not in blocks, "), t.returned);
    at = put(at, " returned\n");
    if (write(2, line, at - line) < 0) {} // stderr may be closed
}

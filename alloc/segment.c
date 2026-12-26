// Segments: memory from Linux in pieces of 4 MiB, and a map that knows which addresses are ours.
#include <string.h>
#include <sys/mman.h>
#include "internal.h"

// ANCHOR: map
// One bit for every 4 MiB that a program can address (47 bits). That's 4 MiB of zeros, and Linux only gives us the
// few pages of it that we touch.
static _Atomic uint64_t ours[1UL << (47 - 22 - 6)];

struct segment *segment_of(const void *p) {
    uintptr_t number = (uintptr_t)p / SEGMENT_SIZE;
    if (number >= 1UL << (47 - 22)) return NULL;
    if (!(atomic_load_explicit(&ours[number / 64], memory_order_relaxed) >> number % 64 & 1)) return NULL;
    return (struct segment *)(number * SEGMENT_SIZE);
}
// ANCHOR_END: map

// ANCHOR: new
// `bytes` and `align` are for the one block of a HUGE segment.
struct segment *segment_new(enum kind kind, size_t bytes, size_t align) {
    size_t offset = 0, size = SEGMENT_SIZE;
    if (kind == HUGE) {
        offset = (sizeof(struct segment) + align - 1) & ~(align - 1);
        size = (offset + bytes + 4095) & ~4095UL;
    }
    // mmap only aligns to 4 KiB. So we ask for 4 MiB too much, and give back what's before and after the aligned part.
    char *raw = mmap(NULL, size + SEGMENT_SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (raw == MAP_FAILED) return NULL;
    char *at = (char *)(((uintptr_t)raw + SEGMENT_SIZE - 1) & ~(SEGMENT_SIZE - 1));
    if (at > raw) munmap(raw, at - raw);
    munmap(at + size, raw + SEGMENT_SIZE - at);

    struct segment *s = (struct segment *)at; // all zeros, because it's new
    s->kind = kind;
    s->mapped = size;
    if (kind == HUGE) {
        s->huge = at + offset;
    } else {
        s->shift = kind == SMALL ? 16 : 19;
        unsigned pages = SEGMENT_SIZE >> s->shift;
        for (unsigned i = 0; i < pages; i++) s->pages[i].start = at + ((size_t)i << s->shift);
        s->all = s->unused = (~0UL >> (64 - pages)) & ~1UL; // page 0 holds this struct
    }
    uintptr_t number = (uintptr_t)at / SEGMENT_SIZE;
    atomic_fetch_or_explicit(&ours[number / 64], 1UL << number % 64, memory_order_relaxed);
    return s;
}
// ANCHOR_END: new

void segment_free(struct segment *s) {
    uintptr_t number = (uintptr_t)s / SEGMENT_SIZE;
    atomic_fetch_and_explicit(&ours[number / 64], ~(1UL << number % 64), memory_order_relaxed);
    munmap(s, s->mapped);
}

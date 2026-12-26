// Segments: memory from Linux in pieces of 4 MiB, and a map that knows which addresses are ours.
#include <errno.h>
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

static _Atomic size_t mapped, peak, returned;
static _Atomic int unmapping; // threads inside segment_free
static _Atomic bool counting;

size_t huge_offset(size_t align) { return (sizeof(struct segment) + align - 1) & ~(align - 1); }

// ANCHOR: new
// `bytes` and `align` are for the one block of a HUGE segment.
struct segment *segment_new(enum kind kind, size_t bytes, size_t align) {
    size_t offset = 0, size = SEGMENT_SIZE;
    if (kind == HUGE) {
        offset = huge_offset(align);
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

    size_t now = atomic_fetch_add_explicit(&mapped, size, memory_order_relaxed) + size;
    size_t most = atomic_load_explicit(&peak, memory_order_relaxed);
    while (most < now && !atomic_compare_exchange_weak_explicit(&peak, &most, now, memory_order_relaxed, memory_order_relaxed)) {}
    return s;
}
// ANCHOR_END: new

void segment_free(struct segment *s) {
    int before = errno; // munmap can fail, and programs expect that free doesn't change errno
    atomic_fetch_add(&unmapping, 1);
    if (!atomic_load(&counting)) { // otherwise the program is ending, and segments_count may be reading this one
        uintptr_t number = (uintptr_t)s / SEGMENT_SIZE;
        atomic_fetch_and_explicit(&ours[number / 64], ~(1UL << number % 64), memory_order_relaxed);
        atomic_fetch_sub_explicit(&mapped, s->mapped, memory_order_relaxed);
        atomic_fetch_add_explicit(&returned, s->mapped, memory_order_relaxed);
        munmap(s, s->mapped);
    }
    atomic_fetch_sub(&unmapping, 1);
    errno = before;
}

// The child has none of the threads that were unmapping something, so it must not wait for them.
void segments_fork_child(void) { atomic_store(&unmapping, 0); }

// Other threads may still run and allocate, so the result is a snapshot, not an exact sum.
struct totals segments_count(void) {
    atomic_store(&counting, true);
    while (atomic_load(&unmapping)) {}
    struct totals t = {mapped, peak, returned, 0};
    for (uintptr_t number = 0; number < 1UL << (47 - 22); number++) {
        struct segment *s = segment_of((void *)(number * SEGMENT_SIZE));
        if (!s) {
            if (number % 64 == 0 && !atomic_load_explicit(&ours[number / 64], memory_order_relaxed)) number += 63;
            continue;
        }
        if (s->kind == HUGE) {
            if (s->huge) t.in_blocks += s->mapped - (s->huge - (char *)s);
            continue;
        }
        for (unsigned i = 1; i < SEGMENT_SIZE >> s->shift; i++)
            t.in_blocks += (size_t)atomic_load_explicit(&s->pages[i].used, memory_order_relaxed) * s->pages[i].block_size;
    }
    return t;
}

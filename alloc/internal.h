// What the files of the real allocator share. Read alloc.c first.
#pragma once
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define SEGMENT_SIZE (4UL << 20) // mapped from Linux at once, and aligned to its own size
#define SMALL_MAX (8UL << 10)    // blocks up to here live in pages of 64 KiB
#define MEDIUM_MAX (64UL << 10)  // blocks up to here live in pages of 512 KiB; larger ones get their own segment
#define SPARES 16                 // freed large blocks that a thread keeps,
#define SPARE_BYTES (16UL << 20)  // together at most this much,
#define SPARE_MAX SEGMENT_SIZE    // and none that's larger than this
#define ALIGN_MAX (2UL << 20)
#define CLASSES 80

enum kind { SMALL, MEDIUM, HUGE };

struct block {
    struct block *next; // only while the block is free; otherwise all of it belongs to the program
};

// ANCHOR: page
// A piece of a segment that holds blocks of one size.
struct page {
    struct block *free;   // blocks that were used and came back
    char *start;          // the first block
    uint64_t magic;       // finds pointers into the middle of a block, see find_page. 0 while the page is unused
    uint32_t block_size;
    uint32_t capacity;    // how many blocks fit
    uint32_t carved;      // blocks from here on were never handed out
    _Atomic uint32_t used; // written by the owner only; atomic because the statistics read it
    struct heap *heap;
    _Atomic(struct block *) remote; // blocks that other threads freed
    struct page *pending_next;      // the next page in heap->pending
    struct page *next, *prev;       // pages of the same class that may have room
    uint8_t cls;
    bool full;            // not in that list
};
// ANCHOR_END: page

// ANCHOR: segment
struct segment {
    enum kind kind;
    uint8_t shift;       // a page has 1 << shift bytes
    size_t mapped;       // bytes, for munmap
    char *huge;          // the one block of a HUGE segment. NULL while it waits in heap->spare
    bool used_before;    // not all zeros any more
    uint64_t all, unused; // one bit for each page
    struct heap *heap;
    struct segment *next, *prev; // segments of the same kind with unused pages
    struct page pages[64];
};
// ANCHOR_END: segment

// ANCHOR: heap
// Belongs to one thread at a time, and only that thread touches it, except for `pending`. Heaps are never freed: when a
// thread ends, its heap waits for the next one. So page->heap can always be trusted.
struct heap {
    struct page *pages[CLASSES];
    struct segment *open[2];        // SMALL and MEDIUM segments that have unused pages
    _Atomic(struct page *) pending; // pages with blocks that other threads freed
    struct segment *spare[SPARES];  // HUGE segments that were freed, for the next large block
    size_t spare_bytes;
    unsigned next_spare;
    struct heap *next_idle;
};
// ANCHOR_END: heap

// ANCHOR: classes
// 16, 32, ... 128, and then eight steps for each doubling: 144, 160, ... 256, 288, ... 65536.
static inline unsigned size_class(size_t size) {
    if (size <= 128) return size ? (size - 1) / 16 : 0;
    unsigned top = 63 - __builtin_clzl(size - 1); // the highest bit that's set
    return 8 + (top - 7) * 8 + (((size - 1) >> (top - 3)) & 7);
}

static inline size_t class_size(unsigned c) {
    if (c < 8) return (c + 1) * 16;
    return (size_t)(8 + c % 8 + 1) << (4 + (c - 8) / 8);
}
// ANCHOR_END: classes

size_t huge_offset(size_t align); // where the block of a HUGE segment starts
struct segment *segment_new(enum kind kind, size_t bytes, size_t align); // NULL if Linux has no memory left
void segment_free(struct segment *s); // leaves errno alone
struct segment *segment_of(const void *p); // NULL if the address isn't in one of our segments
void segments_fork_child(void);

struct totals { size_t mapped, peak, returned, in_blocks; }; // bytes
struct totals segments_count(void); // only at exit: from then on, no segment goes back to Linux

_Noreturn void die(const char *message);

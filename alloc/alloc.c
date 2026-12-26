// A memory allocator that can replace malloc in programs that don't know about it.
//
// A heap owns segments (4 MiB from Linux), a segment is cut into pages, and a page holds blocks of one size.
// Blocks above 64 KiB get a segment of their own.
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "api.h"
#include "internal.h"

#define LIKELY(x) __builtin_expect(!!(x), 1)

static struct heap the_heap;

// No printf here: it could call malloc.
_Noreturn void die(const char *message) {
    if (write(2, message, strlen(message)) < 0) {} // there's nothing left to do about it
    abort();
}

// ---- Pages ----------------------------------------------------------------------------------------------------------

static void page_link(struct heap *h, struct page *page) { // to the front
    page->full = false;
    page->prev = NULL;
    page->next = h->pages[page->cls];
    if (page->next) page->next->prev = page;
    h->pages[page->cls] = page;
}

static void page_unlink(struct heap *h, struct page *page) {
    if (page->next) page->next->prev = page->prev;
    if (page->prev) page->prev->next = page->next;
    else h->pages[page->cls] = page->next;
}

static void segment_link(struct heap *h, struct segment *s) {
    s->prev = NULL;
    s->next = h->open[s->kind];
    if (s->next) s->next->prev = s;
    h->open[s->kind] = s;
}

static void segment_unlink(struct heap *h, struct segment *s) {
    if (s->next) s->next->prev = s->prev;
    if (s->prev) s->prev->next = s->next;
    else h->open[s->kind] = s->next;
}

// ANCHOR: page_new
static struct page *page_new(struct heap *h, unsigned cls) {
    size_t size = class_size(cls);
    enum kind kind = size <= SMALL_MAX ? SMALL : MEDIUM;
    struct segment *s = h->open[kind];
    if (!s) {
        s = segment_new(kind, 0, 0);
        if (!s) return NULL;
        s->heap = h;
        segment_link(h, s);
    }
    struct page *page = &s->pages[__builtin_ctzl(s->unused)];
    s->unused &= s->unused - 1; // clears the lowest bit
    if (!s->unused) segment_unlink(h, s);

    page->heap = h;
    page->cls = cls;
    page->block_size = size;
    page->capacity = (1UL << s->shift) / size;
    page->magic = UINT64_MAX / size + 1;
    page->free = NULL;
    page->carved = 0;
    page_link(h, page);
    return page;
}
// ANCHOR_END: page_new

// ANCHOR: page_release
// Nothing in this page is in use any more. The segment gets it back, and Linux gets the segment back if it's empty.
// shortcut: an empty page in a segment that's still in use keeps its memory; madvise could return it too
static void page_release(struct heap *h, struct page *page) {
    struct segment *s = segment_of(page);
    page_unlink(h, page);
    page->magic = 0;
    if (!s->unused) segment_link(h, s);
    s->unused |= 1UL << (page - s->pages);
    // The only segment with room stays, or a program at the edge would map and unmap it again and again.
    if (s->unused == s->all && (s->next || s->prev)) {
        segment_unlink(h, s);
        segment_free(s);
    }
}
// ANCHOR_END: page_release

// ---- Blocks ---------------------------------------------------------------------------------------------------------

static inline void count_used(struct page *page, int change) {
    uint32_t used = atomic_load_explicit(&page->used, memory_order_relaxed);
    atomic_store_explicit(&page->used, used + change, memory_order_relaxed);
}

// ANCHOR: alloc_slow
static void *alloc_slow(struct heap *h, unsigned cls) {
    struct page *page;
    while ((page = h->pages[cls])) {
        if (page->free) {
            struct block *b = page->free;
            page->free = b->next;
            count_used(page, 1);
            return b;
        }
        if (page->carved < page->capacity) break;
        page_unlink(h, page); // free_local puts it back
        page->full = true;
    }
    if (!page && !(page = page_new(h, cls))) {
        errno = ENOMEM;
        return NULL;
    }
    count_used(page, 1);
    return page->start + (size_t)page->carved++ * page->block_size;
}
// ANCHOR_END: alloc_slow

// ANCHOR: alloc_small
static inline void *alloc_small(size_t size) {
    struct heap *h = &the_heap;
    unsigned cls = size_class(size);
    struct page *page = h->pages[cls];
    if (LIKELY(page && page->free)) {
        struct block *b = page->free;
        page->free = b->next;
        count_used(page, 1);
        return b;
    }
    return alloc_slow(h, cls);
}
// ANCHOR_END: alloc_small

static void *alloc_huge(size_t size, size_t align) {
    struct segment *s = size > PTRDIFF_MAX - 4 * SEGMENT_SIZE ? NULL : segment_new(HUGE, size, align);
    if (!s) {
        errno = ENOMEM;
        return NULL;
    }
    return s->huge;
}

// ANCHOR: free_local
static inline void free_local(struct heap *h, struct page *page, struct block *b) {
    if (page->free == b) die("alloc: block freed twice\n");
    b->next = page->free;
    page->free = b;
    count_used(page, -1);
    if (page->full) page_link(h, page);
    // The last page of a class stays, for the same reason as the last segment.
    if (page->used == 0 && (page->next || page->prev)) page_release(h, page);
}
// ANCHOR_END: free_local

// ANCHOR: find_page
// The page of a block. Stops the program if `p` isn't the start of one.
static inline struct page *find_page(struct segment *s, const void *p) {
    size_t offset = (uintptr_t)p % SEGMENT_SIZE;
    struct page *page = &s->pages[offset >> s->shift];
    // (offset in the page) % block_size == 0, with one multiplication instead of a slow division
    uint64_t in_page = offset & ((1UL << s->shift) - 1);
    if (LIKELY(in_page * page->magic < page->magic)) return page;
    die(page->magic ? "alloc: free of the middle of a block\n" : "alloc: free of an address that isn't ours\n");
}
// ANCHOR_END: find_page

// ---- What programs call ---------------------------------------------------------------------------------------------

void *API(malloc)(size_t size) {
    return LIKELY(size <= MEDIUM_MAX) ? alloc_small(size) : alloc_huge(size, 4096);
}

void API(free)(void *p) {
    if (!p) return;
    struct segment *s = segment_of(p);
    if (!s) die("alloc: free of an address that isn't ours\n");
    if (s->kind == HUGE) {
        if (p != s->huge) die("alloc: free of the middle of a block\n");
        int before = errno; // programs expect that free doesn't change it
        segment_free(s);
        errno = before;
        return;
    }
    struct page *page = find_page(s, p);
    free_local(page->heap, page, p);
}

size_t API(malloc_usable_size)(void *p) {
    if (!p) return 0;
    struct segment *s = segment_of(p);
    if (!s) die("alloc: size of an address that isn't ours\n");
    return s->kind == HUGE ? s->mapped - (s->huge - (char *)s) : find_page(s, p)->block_size;
}

void *API(calloc)(size_t count, size_t size) {
    size_t total;
    if (__builtin_mul_overflow(count, size, &total)) {
        errno = ENOMEM;
        return NULL;
    }
    void *p = API(malloc)(total);
    if (p && total <= MEDIUM_MAX) memset(p, 0, total); // larger ones are new from Linux, and zero already
    return p;
}

// ANCHOR: realloc
// shortcut: a block that grows is always copied; mremap could move large ones without copying
void *API(realloc)(void *old, size_t size) {
    if (!old) return API(malloc)(size);
    if (!size) {
        API(free)(old);
        return NULL;
    }
    size_t have = API(malloc_usable_size)(old);
    if (size <= have && (size >= have / 2 || have == 16)) return old;
    void *new = API(malloc)(size);
    if (!new) return NULL;
    memcpy(new, old, have < size ? have : size);
    API(free)(old);
    return new;
}
// ANCHOR_END: realloc

void *API(reallocarray)(void *old, size_t count, size_t size) {
    size_t total;
    if (__builtin_mul_overflow(count, size, &total)) {
        errno = ENOMEM;
        return NULL;
    }
    return API(realloc)(old, total);
}

// ANCHOR: memalign
void *API(memalign)(size_t align, size_t size) {
    if (!align || align & (align - 1)) {
        errno = EINVAL;
        return NULL;
    }
    if (align <= 16) return API(malloc)(size);
    if (align <= MEDIUM_MAX && size <= MEDIUM_MAX) {
        // Blocks of a power of two are aligned to their own size, because pages are.
        size_t block = size < align ? align : 1UL << (64 - __builtin_clzl(size - 1));
        return alloc_small(block);
    }
    // shortcut: no alignment above 2 MiB, because the block must start in the first 4 MiB of its segment
    if (align > ALIGN_MAX) {
        errno = ENOMEM;
        return NULL;
    }
    return alloc_huge(size, align < 4096 ? 4096 : align);
}
// ANCHOR_END: memalign

void *API(aligned_alloc)(size_t align, size_t size) { return API(memalign)(align, size); }

int API(posix_memalign)(void **out, size_t align, size_t size) {
    if (align % sizeof(void *)) return EINVAL;
    int before = errno;
    void *p = API(memalign)(align, size);
    int error = errno;
    errno = before; // this function reports errors in its result only
    if (!p) return error;
    *out = p;
    return 0;
}

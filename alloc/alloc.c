// A memory allocator that can replace malloc in programs that don't know about it.
//
// Each thread has a heap, a heap owns segments (4 MiB from Linux), a segment is cut into pages, and a page holds blocks
// of one size. Blocks above 64 KiB get a segment of their own.
#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include "api.h"
#include "internal.h"

#define LIKELY(x) __builtin_expect(!!(x), 1)

// ANCHOR: my_heap
// A new thread starts with a heap that has nothing in it. So malloc needn't ask whether the thread has one already:
// it finds no block, takes the slow path, and that one asks.
static struct heap no_heap;
static __thread struct heap *my_heap = &no_heap;
// ANCHOR_END: my_heap

// No printf here: it could call malloc.
_Noreturn void die(const char *message) {
    if (write(2, message, strlen(message)) < 0) {} // there's nothing left to do about it
    abort();
}

static struct heap *idle_take(void);
static void idle_give(struct heap *h);
static struct segment *segment_new_or_collect(struct heap *h, enum kind kind, size_t bytes, size_t align);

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
        // Threads that ended may have blocks that were freed later. One idle heap for each new segment is enough.
        struct heap *idle = idle_take();
        if (idle) idle_give(idle);
        s = segment_new_or_collect(h, kind, 0, 0);
        if (s) {
            s->heap = h;
            segment_link(h, s);
        }
        s = h->open[kind]; // even without a new one, collecting may have emptied a page
        if (!s) return NULL;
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

static struct heap *heap_get(void);

// ANCHOR: free_local
static inline void free_local(struct heap *h, struct page *page, struct block *b) {
    if (page->free == b) die("alloc: block freed twice\n");
    b->next = page->free;
    page->free = b;
    count_used(page, -1);
    if (page->full) page_link(h, page);
    // The last page of a class stays, for the same reason as the last segment.
    if (atomic_load_explicit(&page->used, memory_order_relaxed) == 0 && (page->next || page->prev)) page_release(h, page);
}
// ANCHOR_END: free_local

// ANCHOR: free_remote
// Another thread's block. We can't touch the page's own list, so we leave the block where the owner will find it.
static void free_remote(struct page *page, struct block *b) {
    struct block *first = atomic_load_explicit(&page->remote, memory_order_relaxed);
    do {
        if (first == b) die("alloc: block freed twice\n");
        b->next = first;
    } while (!atomic_compare_exchange_weak_explicit(&page->remote, &first, b, memory_order_acq_rel, memory_order_relaxed));
    if (first) return; // whoever left the first block tells the owner

    // The page can't disappear before we're done: its owner still counts our block as used.
    struct heap *h = page->heap;
    struct page *top = atomic_load_explicit(&h->pending, memory_order_relaxed);
    do {
        page->pending_next = top;
    } while (!atomic_compare_exchange_weak_explicit(&h->pending, &top, page, memory_order_release, memory_order_relaxed));
}
// ANCHOR_END: free_remote

// ANCHOR: heap_collect
// Takes back what other threads freed.
static void heap_collect(struct heap *h) {
    if (!atomic_load_explicit(&h->pending, memory_order_relaxed)) return;
    struct page *page = atomic_exchange_explicit(&h->pending, NULL, memory_order_acquire);
    while (page) {
        // First this, then the blocks. Once `remote` is empty, another thread may put this page into `pending` again,
        // and that overwrites pending_next.
        struct page *next = page->pending_next;
        struct block *b = atomic_exchange_explicit(&page->remote, NULL, memory_order_acq_rel);
        while (b) {
            struct block *after = b->next;
            free_local(h, page, b); // the last one may release the page, or even its segment
            b = after;
        }
        page = next;
    }
}
// ANCHOR_END: heap_collect

// ANCHOR: alloc_slow
static void *alloc_slow(struct heap *h, unsigned cls) {
    if (h == &no_heap && !(h = heap_get())) {
        errno = ENOMEM;
        return NULL;
    }
    struct page *page;
    bool collected = false;
again:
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
    if (!page && !collected) {
        heap_collect(h);
        collected = true;
        goto again;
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
    struct heap *h = my_heap;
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

// ANCHOR: huge
// shortcut: each block above 64 KiB is a mapping of its own, and Linux allows about 65,000 of those for a process
static void *alloc_huge(size_t size, size_t align) {
    if (size > PTRDIFF_MAX - 4 * SEGMENT_SIZE) {
        errno = ENOMEM;
        return NULL;
    }
    struct heap *h = my_heap;
    size_t need = huge_offset(align) + size;
    for (int i = 0; i < SPARES; i++) {
        struct segment *s = h->spare[i];
        if (!s || s->mapped < need || s->mapped / 2 > need) continue;
        h->spare[i] = NULL;
        h->spare_bytes -= s->mapped;
        return s->huge = (char *)s + huge_offset(align);
    }
    struct segment *s = segment_new_or_collect(h, HUGE, size, align);
    if (!s) {
        errno = ENOMEM;
        return NULL;
    }
    return s->huge;
}

static void spare_drop(struct heap *h, unsigned i) {
    if (!h->spare[i]) return;
    h->spare_bytes -= h->spare[i]->mapped;
    segment_free(h->spare[i]);
    h->spare[i] = NULL;
}

static void free_huge(struct segment *s) {
    struct heap *h = my_heap;
    if (h == &no_heap || s->mapped > SPARE_MAX) {
        segment_free(s);
        return;
    }
    s->huge = NULL;
    s->used_before = true;
    unsigned place = 0;
    while (place < SPARES && h->spare[place]) place++;
    while (place == SPARES || h->spare_bytes + s->mapped > SPARE_BYTES) {
        unsigned i = h->next_spare++ % SPARES; // each one's turn comes
        spare_drop(h, i);
        if (place == SPARES) place = i;
    }
    h->spare[place] = s;
    h->spare_bytes += s->mapped;
}
// ANCHOR_END: huge

// ANCHOR: find_page
// The page of a block. Stops the program if `p` is in the middle of one. (It doesn't notice an address that would be a
// block, but was never handed out.)
static inline struct page *find_page(struct segment *s, const void *p) {
    size_t offset = (uintptr_t)p % SEGMENT_SIZE;
    struct page *page = &s->pages[offset >> s->shift];
    // (offset in the page) % block_size == 0, with one multiplication instead of a slow division
    uint64_t in_page = offset & ((1UL << s->shift) - 1);
    if (LIKELY(in_page * page->magic < page->magic)) return page;
    die(page->magic ? "alloc: free of the middle of a block\n" : "alloc: free of an address that isn't ours\n");
}
// ANCHOR_END: find_page

// ---- Heaps ----------------------------------------------------------------------------------------------------------

// Guards the list below. Recursive, because another library's fork handler may allocate while we hold it for a fork.
static pthread_mutex_t heaps_lock = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;
static struct heap *idle_first, *idle_last; // heaps of threads that ended
static pthread_key_t at_thread_exit;
static bool started;

// ANCHOR: idle
static struct heap *idle_take(void) {
    pthread_mutex_lock(&heaps_lock);
    struct heap *h = idle_first;
    if (h && !(idle_first = h->next_idle)) idle_last = NULL;
    pthread_mutex_unlock(&heaps_lock);
    return h;
}

// Returns everything that's empty, also the last pages and segments that a busy heap keeps.
static void heap_trim(struct heap *h) {
    heap_collect(h);
    for (unsigned c = 0; c < CLASSES; c++)
        for (struct page *page = h->pages[c], *next; page; page = next) {
            next = page->next;
            if (atomic_load_explicit(&page->used, memory_order_relaxed) == 0) page_release(h, page);
        }
    for (int kind = SMALL; kind <= MEDIUM; kind++)
        for (struct segment *s = h->open[kind], *next; s; s = next) {
            next = s->next;
            if (s->unused != s->all) continue;
            segment_unlink(h, s);
            segment_free(s);
        }
    for (unsigned i = 0; i < SPARES; i++) spare_drop(h, i);
}

static void idle_give(struct heap *h) {
    heap_trim(h);
    pthread_mutex_lock(&heaps_lock);
    h->next_idle = NULL;
    if (idle_last) idle_last->next_idle = h;
    else idle_first = h;
    idle_last = h;
    pthread_mutex_unlock(&heaps_lock);
}
// ANCHOR_END: idle

// ANCHOR: collect_all
// Linux has no more memory for us. Before we say so, we return everything that's free, in all heaps that we may touch.
static struct segment *segment_new_or_collect(struct heap *h, enum kind kind, size_t bytes, size_t align) {
    struct segment *s = segment_new(kind, bytes, align);
    if (s) return s;
    if (h != &no_heap) heap_trim(h);
    pthread_mutex_lock(&heaps_lock);
    struct heap *idle = idle_first; // the whole line at once, so that we meet each one only once
    idle_first = idle_last = NULL;
    pthread_mutex_unlock(&heaps_lock);
    while (idle) {
        struct heap *next = idle->next_idle;
        idle_give(idle);
        idle = next;
    }
    return segment_new(kind, bytes, align);
}
// ANCHOR_END: collect_all

// ANCHOR: heap_get
static struct heap *heap_get(void) {
    struct heap *h = idle_take();
    if (!h) {
        h = mmap(NULL, sizeof *h, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (h == MAP_FAILED) return NULL;
    }
    my_heap = h; // before the next line, which may call malloc
    if (started) pthread_setspecific(at_thread_exit, h);
    return h;
}

// Runs when a thread ends. If another library's cleanup allocates after this, the thread gets a heap again, and
// this runs again.
static void heap_retire(void *h) {
    my_heap = &no_heap;
    idle_give(h);
}
// ANCHOR_END: heap_get

// ANCHOR: fork
// fork copies only the thread that calls it. If another one holds the lock at that moment, nobody in the child can ever
// open it. So we take it first.
// shortcut: the child loses what's in the heaps of the threads that it doesn't have; most children call exec soon anyway
static void before_fork(void) { pthread_mutex_lock(&heaps_lock); }
static void after_fork_parent(void) { pthread_mutex_unlock(&heaps_lock); }
static void after_fork_child(void) {
    heaps_lock = (pthread_mutex_t)PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;
    segments_fork_child();
}
// ANCHOR_END: fork

// The library is linked with `-z initfirst`, so this runs before all other libraries start. Then our fork handlers are the
// first in line: `before_fork` runs after everybody else's, and `after_fork_child` before. Otherwise another library's
// handler could allocate in the child while the lock is still closed, and wait forever.
__attribute__((constructor)) static void start(void) {
    if (pthread_key_create(&at_thread_exit, heap_retire)) die("alloc: no room for a thread key\n");
    started = true;
    if (my_heap != &no_heap) pthread_setspecific(at_thread_exit, my_heap); // somebody allocated before us
    pthread_atfork(before_fork, after_fork_parent, after_fork_child);
}

// ---- What programs call ---------------------------------------------------------------------------------------------

void *API(malloc)(size_t size) {
    return LIKELY(size <= MEDIUM_MAX) ? alloc_small(size) : alloc_huge(size, 4096);
}

void API(free)(void *p) {
    if (!p) return;
    struct segment *s = segment_of(p);
    if (!s) die("alloc: free of an address that isn't ours\n");
    if (s->kind == HUGE) {
        if (p != s->huge) die(s->huge ? "alloc: free of the middle of a block\n" : "alloc: block freed twice\n");
        free_huge(s);
        return;
    }
    struct page *page = find_page(s, p);
    if (LIKELY(page->heap == my_heap)) free_local(page->heap, page, p);
    else free_remote(page, p);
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
    // A large block that's new from Linux is zero already.
    if (p && (total <= MEDIUM_MAX || segment_of(p)->used_before)) memset(p, 0, total);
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

void *API(valloc)(size_t size) { return API(memalign)(4096, size); }
void *API(pvalloc)(size_t size) {
    // too large to round up: memalign says no to that as well
    return API(memalign)(4096, size > SIZE_MAX - 4095 ? size : (size + 4095) & ~4095UL);
}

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

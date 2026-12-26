// The simplest allocator that works: one list of free blocks, one lock. It's here to be measured, not used.
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include "api.h"

// ANCHOR: header
// Sits right before every block. 16 bytes, so that the block after it is aligned to 16 as well.
struct header {
    size_t size;         // of the header and the block together, a multiple of 16
    struct header *next; // the next free one; only used while this one is free
};
// ANCHOR_END: header

static struct header *free_list; // sorted by address
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

// ANCHOR: give
// Puts a block into the free list, and joins it with its neighbours if they're free too.
static void give(struct header *h) {
    struct header *before = NULL, *after = free_list;
    while (after && after < h) {
        before = after;
        after = after->next;
    }
    h->next = after;
    if (after && (char *)h + h->size == (char *)after) {
        h->size += after->size;
        h->next = after->next;
    }
    if (!before) {
        free_list = h;
    } else if ((char *)before + before->size == (char *)h) {
        before->size += h->size;
        before->next = h->next;
    } else {
        before->next = h;
    }
}
// ANCHOR_END: give

// ANCHOR: take
// Takes the first free block that's large enough, and cuts off what isn't needed.
static struct header *take(size_t need) {
    for (struct header **link = &free_list; *link; link = &(*link)->next) {
        struct header *h = *link;
        if (h->size < need) continue;
        if (h->size == need) {
            *link = h->next;
        } else {
            struct header *rest = (struct header *)((char *)h + need);
            rest->size = h->size - need;
            rest->next = h->next;
            *link = rest;
            h->size = need;
        }
        return h;
    }
    return NULL;
}
// ANCHOR_END: take

// ANCHOR: malloc
void *API(malloc)(size_t size) {
    if (size > PTRDIFF_MAX - (2UL << 20)) {
        errno = ENOMEM;
        return NULL;
    }
    size_t need = (size + sizeof(struct header) + 15) & ~15UL;
    pthread_mutex_lock(&lock);
    struct header *h = take(need);
    if (!h) {
        // shortcut: memory never goes back to Linux, alloc.c does that
        size_t step = (need + (1UL << 20) - 1) & ~((1UL << 20) - 1);
        h = mmap(NULL, step, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (h == MAP_FAILED) {
            pthread_mutex_unlock(&lock);
            errno = ENOMEM;
            return NULL;
        }
        h->size = step;
        give(h);
        h = take(need);
    }
    pthread_mutex_unlock(&lock);
    return h + 1;
}
// ANCHOR_END: malloc

// ANCHOR: free
void API(free)(void *p) {
    if (!p) return;
    pthread_mutex_lock(&lock);
    give((struct header *)p - 1);
    pthread_mutex_unlock(&lock);
}
// ANCHOR_END: free

size_t API(malloc_usable_size)(void *p) {
    return p ? ((struct header *)p - 1)->size - sizeof(struct header) : 0;
}

void *API(calloc)(size_t count, size_t size) {
    size_t total;
    if (__builtin_mul_overflow(count, size, &total)) total = SIZE_MAX;
    void *p = API(malloc)(total);
    return p ? memset(p, 0, total) : NULL;
}

void *API(realloc)(void *old, size_t size) {
    if (!old) return API(malloc)(size);
    if (!size) {
        API(free)(old);
        return NULL;
    }
    size_t had = API(malloc_usable_size)(old);
    void *new = API(malloc)(size);
    if (!new) return NULL;
    memcpy(new, old, had < size ? had : size);
    API(free)(old);
    return new;
}

void *API(reallocarray)(void *old, size_t count, size_t size) {
    size_t total;
    if (__builtin_mul_overflow(count, size, &total)) total = SIZE_MAX;
    return API(realloc)(old, total);
}

// shortcut: no alignment above 16, so most real programs can't use this one; alloc.c can do it
void *API(memalign)(size_t align, size_t size) {
    if (align <= 16) return API(malloc)(size);
    errno = ENOMEM;
    return NULL;
}
void *API(aligned_alloc)(size_t align, size_t size) { return API(memalign)(align, size); }
void *API(valloc)(size_t size) { return API(memalign)(4096, size); }
void *API(pvalloc)(size_t size) {
    // too large to round up: memalign says no to that as well
    return API(memalign)(4096, size > SIZE_MAX - 4095 ? size : (size + 4095) & ~4095UL);
}

int API(posix_memalign)(void **out, size_t align, size_t size) {
    void *p = API(memalign)(align, size);
    if (!p) return ENOMEM;
    *out = p;
    return 0;
}

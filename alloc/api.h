// The functions that both allocators export. Compiled with -DALLOC_PREFIXED, `malloc` is called `a_malloc`, and so on:
// the tests use that, so that a broken allocator doesn't take the test program down with it.
#pragma once
#include <stddef.h>

#ifdef ALLOC_PREFIXED
#define API(name) a_##name
#else
#define API(name) name
#endif
#define EXPORT __attribute__((visibility("default")))

EXPORT void *API(malloc)(size_t size);
EXPORT void *API(calloc)(size_t count, size_t size);
EXPORT void *API(realloc)(void *old, size_t size);
EXPORT void API(free)(void *p);
EXPORT void *API(reallocarray)(void *old, size_t count, size_t size);
EXPORT void *API(aligned_alloc)(size_t align, size_t size);
EXPORT int API(posix_memalign)(void **out, size_t align, size_t size);
EXPORT void *API(memalign)(size_t align, size_t size);
EXPORT void *API(valloc)(size_t size);
EXPORT void *API(pvalloc)(size_t size);
EXPORT size_t API(malloc_usable_size)(void *p);

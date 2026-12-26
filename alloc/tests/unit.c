// One thread, one property at a time. Built twice: for simple.c, and with -DREAL for the real allocator.
#include <unistd.h>
#include "test.h"

static void test_alignment(void) {
    for (size_t size = 0; size <= 4096; size++) {
        char *p = a_malloc(size);
        CHECK(p && (uintptr_t)p % 16 == 0, "size %zu gives %p", size, (void *)p);
        memset(p, 1, size);
        a_free(p);
    }
}

static void test_zero_size(void) {
    void *a = a_malloc(0), *b = a_malloc(0);
    CHECK(a && b && a != b);
    a_free(a);
    a_free(b);
    a_free(NULL);
}

static void test_calloc(void) {
    for (size_t size = 1; size <= 1 << 20; size *= 3) {
        void *dirty = a_malloc(size);
        memset(dirty, 0xAA, size);
        a_free(dirty);
        unsigned char *p = a_calloc(size, 1);
        for (size_t i = 0; i < size; i++) CHECK(p[i] == 0, "size %zu, byte %zu is %d", size, i, p[i]);
        a_free(p);
    }
    errno = 0;
    CHECK(a_calloc(SIZE_MAX / 2, 3) == NULL && errno == ENOMEM);
    errno = 0;
    CHECK(a_reallocarray(NULL, SIZE_MAX / 2, 3) == NULL && errno == ENOMEM);
}

static void test_too_big(void) {
    for (size_t size = PTRDIFF_MAX - 4096UL; size >= PTRDIFF_MAX - 4096UL; size += PTRDIFF_MAX / 4) {
        errno = 0;
        CHECK(a_malloc(size) == NULL && errno == ENOMEM, "size %zu", size);
    }
    errno = 0;
    CHECK(a_malloc(SIZE_MAX) == NULL && errno == ENOMEM);
    char *p = a_malloc(100);
    memset(p, 7, 100);
    errno = 0;
    CHECK(a_realloc(p, SIZE_MAX) == NULL && errno == ENOMEM);
    CHECK(p[0] == 7 && p[99] == 7, "a failed realloc must leave the old block alone");
    a_free(p);
}

static unsigned char *resized(unsigned char *p, size_t old, size_t new) {
    p = a_realloc(p, new);
    CHECK(p, "%zu to %zu", old, new);
    for (size_t i = 0; i < (old < new ? old : new); i++)
        CHECK(p[i] == (unsigned char)(i * 31), "%zu to %zu: byte %zu", old, new, i);
    for (size_t i = 0; i < new; i++) p[i] = i * 31;
    return p;
}

static void test_realloc(void) {
    unsigned char *p = resized(NULL, 0, 1);
    size_t size = 1;
    for (; size < 1 << 20; size *= 2) p = resized(p, size, size * 2);
    for (; size > 1; size /= 2) p = resized(p, size, size / 2);
    CHECK(a_realloc(p, 0) == NULL, "realloc(p, 0) frees, as in glibc");
}

static const struct test tests[] = {
    {"alignment", test_alignment},
    {"zero_size", test_zero_size},
    {"calloc", test_calloc},
    {"too_big", test_too_big},
    {"realloc", test_realloc},
};

int main(int argc, char **argv) {
    return run_tests(tests, sizeof tests / sizeof *tests, argc, argv);
}

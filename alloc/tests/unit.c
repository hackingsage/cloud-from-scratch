// One thread, one property at a time. Built twice: for simple.c, and with -DREAL for the real allocator.
#include <signal.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>
#include "test.h"

// Ours is found before the C library's, so the allocator calls this one.
static bool refuse_munmap;
int munmap(void *at, size_t size) {
    if (!refuse_munmap) return syscall(SYS_munmap, at, size);
    errno = ENOMEM; // Linux does say this, if a process has too many mappings
    return -1;
}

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

#ifdef REAL
#include "../internal.h"

static void test_classes(void) {
    for (size_t n = 1; n <= MEDIUM_MAX; n++) {
        unsigned c = size_class(n);
        size_t size = class_size(c);
        CHECK(c < CLASSES && size >= n && size % 16 == 0, "%zu gets class %u of %zu", n, c, size);
        CHECK(c == 0 || class_size(c - 1) < n, "%zu fits into a smaller class than %u", n, c);
        CHECK(n <= 128 || (size - n) * 8 <= n, "%zu wastes %zu", n, size - n);
    }
}

static void test_aligned(void) {
    static const size_t sizes[] = {0, 1, 100, 5000, 3 << 20};
    for (size_t align = 16; align <= 2 << 20; align *= 2)
        for (size_t i = 0; i < sizeof sizes / sizeof *sizes; i++) {
            void *p[4] = {a_aligned_alloc(align, sizes[i]), a_memalign(align, sizes[i])};
            CHECK(a_posix_memalign(&p[2], align, sizes[i]) == 0);
            CHECK(a_posix_memalign(&p[3], align, sizes[i]) == 0);
            for (int j = 0; j < 4; j++) {
                CHECK(p[j] && (uintptr_t)p[j] % align == 0, "align %zu, size %zu: %p", align, sizes[i], p[j]);
                CHECK(a_malloc_usable_size(p[j]) >= sizes[i]);
                memset(p[j], j, sizes[i]);
            }
            for (int j = 0; j < 4; j++) {
                CHECK(sizes[i] == 0 || *(char *)p[j] == j);
                a_free(p[j]);
            }
        }
    void *p = &p;
    errno = 0;
    CHECK(a_aligned_alloc(48, 100) == NULL && errno == EINVAL);
    CHECK(a_posix_memalign(&p, 48, 100) == EINVAL && a_posix_memalign(&p, 4, 100) == EINVAL && p == &p);
    CHECK(a_posix_memalign(&p, 4 << 20, 100) == ENOMEM);
    errno = 0;
    CHECK(a_aligned_alloc(4096, SIZE_MAX - 100) == NULL && errno == ENOMEM);
}

static void test_usable_size(void) {
    for (size_t size = 1; size < 10 << 20; size += size / 3 + 1) {
        char *p = a_malloc(size), *q = a_malloc(size);
        size_t have = a_malloc_usable_size(p);
        CHECK(have >= size);
        memset(q, 5, size);
        memset(p, 6, have);
        CHECK(q[0] == 5 && q[size - 1] == 5, "size %zu", size);
        a_free(p);
        a_free(q);
    }
    CHECK(a_malloc_usable_size(NULL) == 0);
}

// Linux refuses more memory. That must be an answer, not a crash, and freeing must help.
static void test_out_of_memory(void) {
    static void *blocks[1 << 20];
    static const size_t sizes[] = {1 << 20, 1000, 40000};
    struct rlimit old, low;
    getrlimit(RLIMIT_AS, &old);
    low = old;
    low.rlim_cur = (memory_kib("VmSize") << 10) + (64 << 20);
    for (int i = 0; i < 3; i++) {
        CHECK(setrlimit(RLIMIT_AS, &low) == 0);
        size_t count = 0;
        errno = 0;
        while (count < 1 << 20 && (blocks[count] = a_malloc(sizes[i]))) memset(blocks[count++], 1, 8);
        CHECK(count > 100 / (sizes[i] == 1 << 20 ? 4 : 1) && count < 1 << 20 && errno == ENOMEM, "size %zu: %zu blocks", sizes[i], count);
        for (size_t j = count / 2; j < count; j++) a_free(blocks[j]);
        for (size_t j = count / 2; j < count / 2 + count / 4; j++) CHECK((blocks[j] = a_malloc(sizes[i])), "size %zu", sizes[i]);
        for (size_t j = 0; j < count / 2 + count / 4; j++) a_free(blocks[j]);
        setrlimit(RLIMIT_AS, &old);
    }
}

static void test_errno(void) {
    enum { COUNT = 20000 }; // enough for several segments
    static void *small[COUNT];
    for (int i = 0; i < COUNT; i++) small[i] = a_malloc(1000);
    void *huge = a_malloc(10 << 20);
    refuse_munmap = true;
    errno = 1234;
    for (int i = 0; i < COUNT; i++) a_free(small[i]);
    CHECK(errno == 1234, "after small blocks");
    a_free(huge);
    CHECK(errno == 1234, "after a huge block");
    refuse_munmap = false;
}

static void test_page_aligned(void) {
    for (size_t size = 0; size < 300000; size += 4999) {
        char *v = a_valloc(size), *p = a_pvalloc(size);
        CHECK(v && p && (uintptr_t)v % 4096 == 0 && (uintptr_t)p % 4096 == 0, "size %zu", size);
        CHECK(a_malloc_usable_size(p) >= ((size + 4095) & ~4095UL), "pvalloc promises whole pages");
        memset(v, 1, size);
        memset(p, 2, size);
        a_free(v);
        a_free(p);
    }
    errno = 0;
    CHECK(a_pvalloc(SIZE_MAX - 100) == NULL && errno == ENOMEM);
}

// Large blocks are kept for a while. They must come back whole, clean for calloc, and not without limit.
static void test_large_reuse(void) {
    for (size_t size = 70000; size < 3 << 20; size += size / 3) {
        char *p = a_malloc(size);
        memset(p, 0xAA, size);
        a_free(p);
        p = a_calloc(1, size - 1000);
        for (size_t i = 0; i < size - 1000; i++) CHECK(p[i] == 0, "size %zu, byte %zu", size, i);
        a_free(p);
        p = a_aligned_alloc(1 << 20, size - 2000);
        CHECK(p && (uintptr_t)p % (1 << 20) == 0 && a_malloc_usable_size(p) >= size - 2000);
        memset(p, 0xBB, size - 2000);
        a_free(p);
    }
    static void *blocks[200];
    long before = memory_kib("VmRSS");
    for (int i = 0; i < 200; i++) memset(blocks[i] = a_malloc(1 << 20), 1, 1 << 20);
    for (int i = 0; i < 200; i++) a_free(blocks[i]);
    long after = memory_kib("VmRSS");
    CHECK(after - before < 17 << 10, "%ld KiB before, %ld after", before, after);
}

static void test_memory_returns(void) {
    enum { COUNT = (512 << 20) / 1000 };
    static void *blocks[COUNT];
    memset(blocks, 1, sizeof blocks);
    long before = memory_kib("VmRSS");
    for (int i = 0; i < COUNT; i++) memset(blocks[i] = a_malloc(1000), 1, 1000);
    long most = memory_kib("VmRSS");
    CHECK(most - before > 500 << 10, "the test must really use the memory");
    for (int i = 0; i < COUNT; i++) a_free(blocks[i]);
    long after = memory_kib("VmRSS");
    CHECK(after - before < 16 << 10, "%ld KiB before, %ld after", before, after);
}

static int on_stack;
static void free_twice(void) { void *p = a_malloc(100); a_free(p); a_free(p); }
static void free_large_twice(void) { void *p = a_malloc(1 << 20); a_free(p); a_free(p); }
static void free_huge_twice(void) { void *p = a_malloc(10 << 20); a_free(p); a_free(p); }
static void free_middle(void) { a_free((char *)a_malloc(100) + 16); }
static void free_huge_middle(void) { a_free((char *)a_malloc(1 << 20) + 16); }
static void free_static(void) { a_free(&on_stack); }
static void free_nonsense(void) { a_free((void *)0x7ffffffffff0); }
static void free_noncanonical(void) { a_free((void *)0xdeadbeefdeadbee0); }
static void free_unused_page(void) { // the last page of a segment, which these tests never get to
    a_free((void *)(((uintptr_t)a_malloc(100) | (SEGMENT_SIZE - 1)) + 1 - (64 << 10)));
}

static void test_misuse(void) {
    static const struct { void (*run)(void); const char *message; } cases[] = {
        {free_twice, "alloc: block freed twice\n"},
        {free_large_twice, "alloc: block freed twice\n"},
        {free_huge_twice, "alloc: free of an address that isn't ours\n"},
        {free_middle, "alloc: free of the middle of a block\n"},
        {free_huge_middle, "alloc: free of the middle of a block\n"},
        {free_static, "alloc: free of an address that isn't ours\n"},
        {free_nonsense, "alloc: free of an address that isn't ours\n"},
        {free_noncanonical, "alloc: free of an address that isn't ours\n"},
        {free_unused_page, "alloc: free of an address that isn't ours\n"},
    };
    for (size_t i = 0; i < sizeof cases / sizeof *cases; i++) {
        int err[2], status;
        char said[200] = "";
        CHECK(pipe(err) == 0);
        pid_t child = fork();
        if (child == 0) {
            setrlimit(RLIMIT_CORE, &(struct rlimit){0, 0});
            dup2(err[1], 2);
            cases[i].run();
            _exit(0);
        }
        close(err[1]);
        ssize_t n = read(err[0], said, sizeof said - 1);
        close(err[0]);
        waitpid(child, &status, 0);
        CHECK(n > 0 && !strcmp(said, cases[i].message), "case %zu said: %s", i, said);
        CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGABRT, "case %zu", i);
    }
}
#endif

static const struct test tests[] = {
    {"alignment", test_alignment},
    {"zero_size", test_zero_size},
    {"calloc", test_calloc},
    {"too_big", test_too_big},
    {"realloc", test_realloc},
#ifdef REAL
    {"classes", test_classes},
    {"aligned", test_aligned},
    {"usable_size", test_usable_size},
    {"out_of_memory", test_out_of_memory},
    {"errno", test_errno},
    {"page_aligned", test_page_aligned},
    {"large_reuse", test_large_reuse},
    {"memory_returns", test_memory_returns},
    {"misuse", test_misuse},
#endif
};

int main(int argc, char **argv) {
    return run_tests(tests, sizeof tests / sizeof *tests, argc, argv);
}

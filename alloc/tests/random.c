// Millions of random calls:  random SEED CALLS. Every block is filled with its own pattern, so blocks that overlap show.
#include <unistd.h>
#include "test.h"

enum { SLOTS = 10000 };
static struct slot { unsigned char *p; size_t size; uint64_t pattern; } slots[SLOTS];
static uint64_t state, seed, call;

static uint64_t next(void) { // splitmix64
    uint64_t z = (state += 0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EB;
    return z ^ (z >> 31);
}

static size_t random_size(void) {
    uint64_t kind = next() % 10000;
    if (kind < 9000) return next() % 512;
    if (kind < 9998) return next() % (256 << 10) >> next() % 10;
    return next() % (8 << 20);
}

// Large blocks are checked at both ends and in steps, or most of the time would go into them.
static size_t step(size_t size, size_t i) { return size < 4096 || i < 64 || i + 128 > size ? 1 : 61; }

static void fill(struct slot *s) {
    s->pattern = next() | 1;
    for (size_t i = 0; i < s->size; i += step(s->size, i)) s->p[i] = (s->pattern * (i + 1)) >> 56;
}

static void check(struct slot *s, size_t size) {
    for (size_t i = 0; i < size; i += step(s->size, i))
        CHECK(s->p[i] == (unsigned char)((s->pattern * (i + 1)) >> 56), "seed %lu, call %lu: byte %zu of %zu changed", seed,
              call, i, s->size);
}

int main(int argc, char **argv) {
    CHECK(argc == 3, "usage: random SEED CALLS");
    state = seed = strtoull(argv[1], NULL, 10);
    uint64_t calls = strtoull(argv[2], NULL, 10);
    for (call = 0; call < calls; call++) {
        struct slot *s = &slots[next() % SLOTS];
        if (s->p && next() % 4) {
            check(s, s->size);
            a_free(s->p);
            s->p = NULL;
            continue;
        }
        size_t size = random_size();
        if (s->p) {
            check(s, s->size);
            struct slot old = *s;
            s->p = a_realloc(s->p, size + 1);
            check(s, old.size < size ? old.size : size);
        } else {
            s->p = next() % 8 ? a_malloc(size) : a_calloc(1, size);
        }
        CHECK(s->p, "seed %lu, call %lu: no memory for %zu", seed, call, size);
        s->size = size;
        fill(s);
    }
    for (struct slot *s = slots; s < slots + SLOTS; s++)
        if (s->p) check(s, s->size), a_free(s->p);
    printf("random %lu: ok\n", seed);
}

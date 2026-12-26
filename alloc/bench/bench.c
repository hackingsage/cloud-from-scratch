// bench MODE THREADS SECONDS: prints pairs of malloc and free per second, the most memory it used in KiB, and the file
// that malloc really came from.
// It calls plain malloc. Choose the allocator with LD_PRELOAD.
#include <dlfcn.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

enum { MAX_THREADS = 64, RING = 1024 };
static int threads;
static _Atomic bool stop;
static pthread_barrier_t start;
static uint64_t pairs[MAX_THREADS];
static struct { _Alignas(64) _Atomic uint32_t head; _Alignas(64) _Atomic uint32_t tail; void *slot[RING]; } rings[MAX_THREADS];

static inline uint64_t next(uint64_t *s) { // xorshift
    *s ^= *s << 13;
    *s ^= *s >> 7;
    return *s ^= *s << 17;
}

static inline void *get(size_t size) {
    char *p = malloc(size);
    if (!p) abort();
    *(uint64_t *)p = size;
    for (size_t i = 4096; i < size; i += 4096) p[i] = 1; // memory that nobody touches doesn't exist
    return p;
}

enum mode { SMALL, MIXED, LARGE };

// Everything stays in this thread: `alive` blocks, of which a random one is replaced each time.
static uint64_t own_blocks(uint64_t seed, int alive, enum mode mode) {
    void **mine = calloc(alive, sizeof *mine);
    uint64_t n = 0;
    while (!atomic_load_explicit(&stop, memory_order_relaxed))
        for (int i = 0; i < (mode == LARGE ? 1 : 100); i++, n++) {
            uint64_t r = next(&seed);
            size_t size = mode == SMALL ? 16 + (r >> 20) % 113                       // up to 128 bytes
                          : mode == MIXED ? 16 + (r >> 20 & (31 << (r >> 40) % 11))  // up to 32 KiB
                                          : 65537 + (r >> 20) % (1000000 - 65536);   // 64 KiB to 1 MB
            void **slot = &mine[(uint32_t)r % alive];
            free(*slot);
            *slot = get(size);
        }
    for (int i = 0; i < alive; i++) free(mine[i]);
    free(mine);
    return n;
}

// Each thread frees what the thread before it allocated.
static uint64_t remote_blocks(uint64_t seed, int me) {
    typeof(rings[0]) *in = &rings[me], *out = &rings[(me + 1) % threads];
    uint64_t n = 0;
    while (!atomic_load_explicit(&stop, memory_order_relaxed)) {
        uint32_t tail = atomic_load_explicit(&out->tail, memory_order_relaxed);
        uint32_t room = RING - (tail - atomic_load_explicit(&out->head, memory_order_acquire));
        for (uint32_t i = 0; i < room; i++, n++) out->slot[(tail + i) % RING] = get(16 + (next(&seed) >> 20) % 497);
        atomic_store_explicit(&out->tail, tail + room, memory_order_release);
        uint32_t head = atomic_load_explicit(&in->head, memory_order_relaxed);
        uint32_t full = atomic_load_explicit(&in->tail, memory_order_acquire);
        for (; head != full; head++) free(in->slot[head % RING]);
        atomic_store_explicit(&in->head, head, memory_order_release);
    }
    return n;
}

static const char *mode;

static void *run(void *number) {
    int me = (intptr_t)number;
    uint64_t seed = 88172645463325252 + me * 7919;
    pthread_barrier_wait(&start);
    if (!strcmp(mode, "small")) pairs[me] = own_blocks(seed, 1000, SMALL);
    else if (!strcmp(mode, "mixed")) pairs[me] = own_blocks(seed, 10000, MIXED);
    else if (!strcmp(mode, "large")) pairs[me] = own_blocks(seed, 20, LARGE);
    else pairs[me] = remote_blocks(seed, me);
    return NULL;
}

int main(int argc, char **argv) {
    if (argc != 4 || (threads = atoi(argv[2])) < 1 || threads > MAX_THREADS || !strstr("small mixed large remote", argv[1])) {
        fprintf(stderr, "usage: bench small|mixed|large|remote THREADS SECONDS\n");
        return 2;
    }
    mode = argv[1];
    pthread_t t[MAX_THREADS];
    pthread_barrier_init(&start, NULL, threads + 1);
    for (intptr_t i = 0; i < threads; i++) pthread_create(&t[i], NULL, run, (void *)i);
    pthread_barrier_wait(&start);
    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    usleep(atof(argv[3]) * 1e6);
    stop = true;
    clock_gettime(CLOCK_MONOTONIC, &b);
    uint64_t sum = 0;
    for (int i = 0; i < threads; i++) pthread_join(t[i], NULL), sum += pairs[i];
    char line[256];
    long most = 0;
    FILE *f = fopen("/proc/self/status", "r");
    while (fgets(line, sizeof line, f))
        if (!strncmp(line, "VmHWM:", 6)) most = atol(line + 6);
    Dl_info info;
    dladdr(dlsym(RTLD_DEFAULT, "malloc"), &info);
    printf("%.0f %ld %s\n", sum / (b.tv_sec - a.tv_sec + (b.tv_nsec - a.tv_nsec) / 1e9), most, info.dli_fname);
}

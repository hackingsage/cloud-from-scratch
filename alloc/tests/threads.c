// Many threads. SCALE=10 in the environment does a tenth of the work, for ThreadSanitizer.
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <signal.h>
#include <stdatomic.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include "test.h"

enum { THREADS = 16 };
static long scale = 1;

static uint64_t random_next(uint64_t *state) { // splitmix64
    uint64_t z = (*state += 0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EB;
    return z ^ (z >> 31);
}

static void run_threads(void *(*run)(void *)) {
    pthread_t threads[THREADS];
    for (long i = 0; i < THREADS; i++) CHECK(pthread_create(&threads[i], NULL, run, (void *)i) == 0);
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
}

// ---- Blocks that are freed by anybody ----

struct parcel { size_t size; uint64_t pattern; unsigned char data[]; };
static _Atomic(struct parcel *) shelf[4096];

static void open_parcel(struct parcel *p) {
    if (!p) return;
    for (size_t i = 0; i < p->size; i++)
        CHECK(p->data[i] == (unsigned char)(p->pattern >> i % 8 * 8), "byte %zu of %zu changed", i, p->size);
    a_free(p);
}

// ANCHOR: pass_around
static void *pass_around(void *number) {
    uint64_t state = (uintptr_t)number;
    for (long i = 0; i < 20000000 / THREADS / scale; i++) {
        uint64_t r = random_next(&state);
        size_t size = r % 1000 ? r >> 10 & 255 : r >> 10 & 65535;
        struct parcel *p = a_malloc(sizeof *p + size);
        CHECK(p);
        p->size = size;
        p->pattern = random_next(&state);
        for (size_t j = 0; j < size; j++) p->data[j] = p->pattern >> j % 8 * 8;
        open_parcel(atomic_exchange(&shelf[r >> 40 & 4095], p));
    }
    return NULL;
}

static void test_pass_around(void) {
    run_threads(pass_around);
    for (int i = 0; i < 4096; i++) open_parcel(atomic_exchange(&shelf[i], NULL)); // their threads are gone
}
// ANCHOR_END: pass_around

// ---- One allocates, another frees ----

enum { RING = 10000 };
static void *ring[RING];
static _Atomic long produced, consumed;

static void *consume(void *unused) {
    (void)unused;
    for (long i = 0; i < 50000000 / scale; i++) {
        while (atomic_load_explicit(&produced, memory_order_acquire) == i) sched_yield();
        a_free(ring[i % RING]);
        atomic_store_explicit(&consumed, i + 1, memory_order_release);
    }
    return NULL;
}

static void test_producer_consumer(void) {
    long before = memory_kib("VmRSS");
    pthread_t consumer;
    pthread_create(&consumer, NULL, consume, NULL);
    for (long i = 0; i < 50000000 / scale; i++) {
        while (i - atomic_load_explicit(&consumed, memory_order_acquire) == RING) sched_yield();
        *(long *)(ring[i % RING] = a_malloc(16 + i % 1000)) = i;
        atomic_store_explicit(&produced, i + 1, memory_order_release);
        if (i % 1000000 == 999999 && scale == 1) {
            long now = memory_kib("VmRSS");
            CHECK(now - before < 64 << 10, "%ld KiB after %ld blocks", now - before, i);
        }
    }
    pthread_join(consumer, NULL);
}

// ---- Threads that come and go ----

static void *left_behind[THREADS][10];

static void *short_life(void *number) {
    void *own[100];
    for (int i = 0; i < 100; i++) memset(own[i] = a_malloc(10 + i * 20), 1, 10);
    for (int i = 0; i < 100; i++) a_free(own[i]);
    for (int i = 0; i < 10; i++) memset(left_behind[(long)number][i] = a_malloc(100 + i * 100), 2, 100);
    return NULL;
}

static void test_short_threads(void) {
    long early = 0;
    for (int round = 0; round < 20000 / THREADS / scale; round++) {
        run_threads(short_life);
        for (int i = 0; i < THREADS; i++)
            for (int j = 0; j < 10; j++) a_free(left_behind[i][j]);
        if (round == 1000 / THREADS / scale) early = memory_kib("VmRSS");
    }
    long end = memory_kib("VmRSS");
    CHECK(scale > 1 || end < early * 3 / 2, "%ld KiB after 1,000 threads, %ld at the end", early, end);
}

static void *burst(void *unused) {
    (void)unused;
    enum { COUNT = (32 << 20) / 512 };
    void **blocks = a_malloc(COUNT * sizeof *blocks);
    for (int i = 0; i < COUNT; i++) memset(blocks[i] = a_malloc(512), 1, 512);
    for (int i = 0; i < COUNT; i++) a_free(blocks[i]);
    a_free(blocks);
    return NULL;
}

static void test_burst_then_alone(void) {
    run_threads(burst);
    long most = memory_kib("VmHWM");
    enum { COUNT = (256 << 20) / 512 };
    void **blocks = a_malloc(COUNT * sizeof *blocks);
    for (int i = 0; i < COUNT; i++) memset(blocks[i] = a_malloc(512), 1, 512);
    long now = memory_kib("VmHWM");
    for (int i = 0; i < COUNT; i++) a_free(blocks[i]);
    a_free(blocks);
    CHECK(scale > 1 || now - most < 16 << 10, "%ld KiB at most with the workers, %ld later", most, now);
}

// ---- Everything is free again, but in other threads' heaps ----

enum { FULL = 800000, WORKERS = 4 };
static void *full[WORKERS][FULL / WORKERS];
static size_t filled[WORKERS];
static sem_t go;

static void fill(int part) {
    size_t n = 0;
    while (n < FULL / WORKERS && (full[part][n] = a_malloc(1000))) n++;
    filled[part] = n;
}
static void empty(void) {
    for (int part = 0; part < WORKERS; part++)
        for (size_t i = 0; i < filled[part]; i++) a_free(full[part][i]);
}
static void *fill_later(void *part) {
    sem_wait(&go);
    fill((long)part);
    return NULL;
}
static void *empty_later(void *unused) {
    (void)unused;
    sem_wait(&go);
    empty();
    return NULL;
}

static void test_usable_again(void) {
    if (scale > 1) return; // ThreadSanitizer needs more addresses than this test allows
    for (int workers_fill = 0; workers_fill < 2; workers_fill++) {
        pthread_t t[WORKERS]; // started before memory is short, because a thread needs some too
        int count = workers_fill ? WORKERS : 1;
        for (long i = 0; i < count; i++) CHECK(pthread_create(&t[i], NULL, workers_fill ? fill_later : empty_later, (void *)i) == 0);
        struct rlimit old, low;
        getrlimit(RLIMIT_AS, &old);
        low = old;
        low.rlim_cur = (memory_kib("VmSize") << 10) + (400L << 20);
        CHECK(setrlimit(RLIMIT_AS, &low) == 0);
        if (!workers_fill)
            for (int part = 0; part < WORKERS; part++) fill(part);
        for (int i = 0; i < count; i++) sem_post(&go);
        for (int i = 0; i < count; i++) pthread_join(t[i], NULL);
        if (workers_fill) {
            CHECK(a_malloc(300 << 20) == NULL, "the test must really fill the memory");
            empty();
        }
        void *p = a_malloc(300 << 20);
        CHECK(p, "all blocks are free, workers filled: %d", workers_fill);
        a_free(p);
        setrlimit(RLIMIT_AS, &old);
    }
}

// ---- Another library's cleanup allocates after ours has run ----

static pthread_key_t late_key;
static _Atomic int late_calls;

static void late(void *round) {
    void *p = a_malloc(200);
    CHECK(p);
    memset(p, 3, 200);
    a_free(p);
    late_calls++;
    // glibc gives up after four rounds. ThreadSanitizer stops watching a thread before that, and crashes on any later code.
    if ((long)round < (scale == 1 ? 10 : 2)) pthread_setspecific(late_key, (void *)((long)round + 1));
}

static void *with_late(void *unused) {
    (void)unused;
    a_free(a_malloc(100));
    pthread_setspecific(late_key, (void *)1);
    return NULL;
}

static void test_late_allocation(void) {
    CHECK(pthread_key_create(&late_key, late) == 0);
    for (int i = 0; i < 50; i++) run_threads(with_late);
    CHECK(late_calls >= 50 * THREADS * 2, "%d", late_calls);
}

// ---- fork while others allocate ----

static _Atomic bool stop;

static void *busy(void *number) {
    uint64_t state = (uintptr_t)number + 100;
    void *mine[64] = {0};
    while (!stop) {
        uint64_t r = random_next(&state);
        a_free(mine[r % 64]);
        mine[r % 64] = a_malloc(r >> 8 & 4095);
        if (r % 512 == 0) a_free(a_malloc(100000)); // its own segment, so locks inside Linux are busy too
    }
    for (int i = 0; i < 64; i++) a_free(mine[i]);
    return NULL;
}

static void *one_block(void *unused) {
    (void)unused;
    a_free(a_malloc(100));
    return NULL;
}

static void *come_and_go(void *unused) { // keeps the lock of the idle heaps busy: a thread takes it when it starts and ends
    (void)unused;
    while (!stop) {
        pthread_t t[4];
        for (int i = 0; i < 4; i++) CHECK(pthread_create(&t[i], NULL, one_block, NULL) == 0);
        for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    }
    return NULL;
}

static void test_fork_busy(void) {
    pthread_t threads[8];
    for (long i = 0; i < 8; i++) pthread_create(&threads[i], NULL, i < 2 ? busy : come_and_go, (void *)i);
    for (int i = 0; i < 2000 / scale; i++) {
        pid_t child = fork();
        CHECK(child >= 0);
        if (child == 0) {
            alarm(5); // ends the child if it waits for a lock that nobody will ever open
            void *blocks[1000];
            for (int j = 0; j < 1000; j++) memset(blocks[j] = a_malloc(j * 4), 4, j * 4);
            for (int j = 0; j < 1000; j++) a_free(blocks[j]);
            pthread_t t; // a new thread asks for the list of idle heaps
            if (scale == 1) {
                pthread_create(&t, NULL, short_life, (void *)1);
                pthread_join(t, NULL);
            }
            _exit(0);
        }
        int status;
        waitpid(child, &status, 0);
        CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0, "child %d ended with status %x", i, status);
    }
    stop = true;
    for (int i = 0; i < 8; i++) pthread_join(threads[i], NULL);
}

static const struct test tests[] = {
    {"short_threads", test_short_threads}, // first, while the process is small
    {"late_allocation", test_late_allocation},
    {"producer_consumer", test_producer_consumer},
    {"pass_around", test_pass_around},
    {"burst_then_alone", test_burst_then_alone},
    {"fork_busy", test_fork_busy},
    {"usable_again", test_usable_again},
};

int main(int argc, char **argv) {
    if (getenv("SCALE")) scale = atol(getenv("SCALE"));
    return run_tests(tests, sizeof tests / sizeof *tests, argc, argv);
}

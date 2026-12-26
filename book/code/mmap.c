// The examples of the chapter "Where Memory Comes From".  gcc -std=gnu11 -O2 -o /tmp/mmap mmap.c && /tmp/mmap
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>

static long resident_mib(void) { // how much real memory this process has
    char line[256];
    long kib = 0;
    FILE *f = fopen("/proc/self/status", "r");
    while (fgets(line, sizeof line, f))
        if (!strncmp(line, "VmRSS:", 6)) kib = atol(line + 6);
    fclose(f);
    return kib / 1024;
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

int main(void) {
    // ANCHOR: ask
    size_t size = 1UL << 30; // 1 GiB
    char *p = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) return 1;
    printf("after mmap of 1024 MiB: %ld MiB\n", resident_mib());

    memset(p, 1, 100 << 20); // use the first 100 MiB
    printf("after using 100 MiB:    %ld MiB\n", resident_mib());

    munmap(p, size);
    printf("after munmap:           %ld MiB\n", resident_mib());
    // ANCHOR_END: ask

    // ANCHOR: cost
    enum { TIMES = 200000 };
    double start = now();
    for (int i = 0; i < TIMES; i++) {
        char *page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        page[0] = 1;
        munmap(page, 4096);
    }
    printf("mmap, touch, munmap:    %.0f ns\n", (now() - start) / TIMES * 1e9);

    start = now();
    for (int i = 0; i < TIMES; i++) {
        char *volatile block = malloc(100); // volatile, or the compiler removes the whole loop
        block[0] = 1;
        free(block);
    }
    printf("malloc, touch, free:    %.0f ns\n", (now() - start) / TIMES * 1e9);
    // ANCHOR_END: cost
}

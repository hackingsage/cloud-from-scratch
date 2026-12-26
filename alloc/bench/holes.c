// Free memory that nobody can use. It calls plain malloc: choose the allocator with LD_PRELOAD.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { COUNT = 50000 };
static void *large[COUNT], *small[COUNT];

static void say(const char *when) {
    char line[256];
    long kib = 0;
    FILE *f = fopen("/proc/self/status", "r");
    while (fgets(line, sizeof line, f))
        if (!strncmp(line, "VmRSS:", 6)) kib = atol(line + 6);
    fclose(f);
    printf("%-44s %4ld MiB   %.2f s\n", when, kib / 1024, clock() / (double)CLOCKS_PER_SEC);
}

int main(void) {
    say("start");
    // ANCHOR: holes
    for (int i = 0; i < COUNT; i++) {
        memset(large[i] = malloc(1000), 1, 1000);
        memset(small[i] = malloc(16), 1, 16);
    }
    say("50,000 blocks of 1000 bytes, small ones between");
    for (int i = 0; i < COUNT; i++) free(large[i]);
    say("the large ones are free again");
    for (int i = 0; i < COUNT; i++) memset(large[i] = malloc(1100), 1, 1100);
    say("50,000 blocks of 1100 bytes");
    // ANCHOR_END: holes
}

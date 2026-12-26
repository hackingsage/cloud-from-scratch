// crowd: 16 threads run over the same function 100 times each.   crowd short: 200 threads that come and go.
// crowd busy: threads that count without a pause.                crowd alone: main ends before the others.
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

_Atomic int hits;
volatile unsigned long busy[4];

__attribute__((noinline)) void tick(int who) {
    atomic_fetch_add(&hits, who >= 0);
}

static void *many(void *who) {
    for (int i = 0; i < 100; i++) {
        tick((int)(long)who);
    }
    return NULL;
}

static void *once(void *who) {
    tick((int)(long)who);
    return NULL;
}

static void *count(void *who) {
    for (;;) busy[(long)who]++;
}

static void *late(void *unused) {
    usleep(300000);
    tick(1);
    printf("still here, %d\n", hits);
    fflush(stdout);
    _exit(0);
    return unused;
}

int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";
    pthread_t t[16];
    if (!strcmp(mode, "short")) {
        for (int round = 0; round < 25; round++) {
            for (long i = 0; i < 8; i++) pthread_create(&t[i], NULL, once, (void *)i);
            for (int i = 0; i < 8; i++) pthread_join(t[i], NULL);
        }
    } else if (!strcmp(mode, "busy")) {
        for (long i = 0; i < 4; i++) pthread_create(&t[i], NULL, count, (void *)i);
        usleep(50000);
        tick(0);
        return 0;
    } else if (!strcmp(mode, "alone")) {
        pthread_create(&t[0], NULL, late, NULL);
        pthread_exit(NULL);
    } else {
        for (long i = 0; i < 16; i++) pthread_create(&t[i], NULL, many, (void *)i);
        for (int i = 0; i < 16; i++) pthread_join(t[i], NULL);
    }
    printf("hits %d\n", hits);
    return 0;
}

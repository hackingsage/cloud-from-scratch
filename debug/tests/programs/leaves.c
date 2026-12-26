// The first thread ends while the others run into breakpoints.   leaves long: they take their time.
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

__attribute__((noinline)) void tick(void) { __asm__(""); }

static int rounds = 200;
static pthread_barrier_t done;

static void *run(void *slow) {
    for (int i = 0; i < rounds; i++) {
        tick();
        if (slow) usleep(1000);
    }
    if (pthread_barrier_wait(&done) == PTHREAD_BARRIER_SERIAL_THREAD) {
        puts("all done");
        exit(0);
    }
    pause();
    return NULL;
}

int main(int argc, char **argv) {
    (void)argv;
    if (argc > 1) rounds = 3000;
    pthread_barrier_init(&done, NULL, 4);
    pthread_t t;
    for (int i = 0; i < 4; i++) pthread_create(&t, NULL, run, argc > 1 ? &rounds : NULL);
    usleep(getpid() * 37 % 3000); // at a different moment each time
    pthread_exit(NULL);
}

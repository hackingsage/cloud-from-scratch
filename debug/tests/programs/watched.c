// watched | watched thread | watched kernel
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

struct all { char c; short s; int i; long l; } all;
int many[5];
char buffer[8];

static void *writer(void *unused) {
    all.i = 77;
    return unused;
}

static int local(int n) {
    int mine = n;
    mine += 5;
    return mine;
}

static void marker(void) { }

int main(int argc, char **argv) {
    marker();
    if (argc > 1 && !strcmp(argv[1], "thread")) {
        pthread_t t;
        pthread_create(&t, NULL, writer, NULL);
        pthread_join(t, NULL);
        return 0;
    }
    if (argc > 1) {
        int ends[2];
        if (pipe(ends) || write(ends[1], "kernel", 7) != 7) return 1;
        if (read(ends[0], buffer, 7) != 7) return 1;
        marker();
        return 0;
    }
    all.c = 'x';
    all.s = -2;
    all.i = 3;
    all.l = 4;
    all.l = 4;
    all.l = 5;
    int sum = local(1) + local(2);
    memset(buffer, 1, sizeof buffer);
    return sum == 13 ? 0 : 1;
}

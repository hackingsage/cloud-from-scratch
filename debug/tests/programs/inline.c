#include <stdio.h>

volatile int sink;

static inline __attribute__((always_inline)) int twice(int x) {
    sink = x;
    return x * 2;
}

static inline __attribute__((always_inline)) int four_times(int x) {
    int half = twice(x);
    return twice(half);
}

__attribute__((noinline)) int work(int n) {
    int a = four_times(n);
    sink = a;
    return a + twice(1);
}

int main(int argc, char **argv) {
    (void)argv;
    printf("%d\n", work(argc) + work(5));
    return 0;
}

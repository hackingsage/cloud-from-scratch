// target HITS: calls `hit` that often, and changes `watched` once in 1,000 rounds of a loop.
#include <stdio.h>
#include <stdlib.h>

volatile long watched, other;

__attribute__((noinline)) void hit(long n) { other = n; }

__attribute__((noinline)) void work(void) {
    for (long i = 0; i < 1000000; i++) {
        other = i;
        if (i % 1000 == 999) watched++;
    }
}

int main(int argc, char **argv) {
    long hits = argc > 1 ? atol(argv[1]) : 1;
    for (long i = 0; i < hits; i++) hit(i);
    work();
    return 0;
}

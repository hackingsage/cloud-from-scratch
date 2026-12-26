// Replaces itself by itself, once. In `where`, there's a long instruction for a breakpoint to damage.
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

volatile long big, after;

__attribute__((noinline)) void where(void) { big = 0x1122334455667788; }

int main(int argc, char **argv) {
    where();
    if (argc < 3)
        execl(argc > 1 ? argv[1] : argv[0], argv[0], "x", "y", NULL);
    do
        after++;
    while (after < 2);
    where();
    printf("big %lx after %ld\n", big, after);
    return 0;
}

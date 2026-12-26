#include <stdio.h>
#include <unistd.h>

int sum;

__attribute__((noinline)) void add(int n) { sum += n; }

int main(int argc, char **argv) {
    (void)argv;
    for (int i = 1; i <= 5; i++) add(i);
    if (argc > 1) { // for tests that join: long enough, and it calls the function again afterwards
        puts("ready");
        fflush(stdout);
        sleep(2);
        for (int i = 1; i <= 5; i++) add(i);
        return sum == 30 ? 0 : 1;
    }
    printf("sum %d\n", sum);
    return 0;
}

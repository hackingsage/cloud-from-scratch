#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

int middle(int n, int (*next)(int));
int bottom(int n);

static int numbers[] = {3, 1, 2};
static int calls;

static int compare(const void *a, const void *b) {
    calls++;
    return *(const int *)a - *(const int *)b;
}

int recursive(int n) {
    int below = n > 0 ? recursive(n - 1) : middle(n, bottom);
    return below + n;
}

static void handler(int number) {
    calls += number;
}

int interrupted(int n) {
    int local = n * 3;
    raise(SIGUSR1);
    return local;
}

__attribute__((noinline)) int smash(int n) {
    volatile unsigned long *frame = __builtin_frame_address(0);
    unsigned long saved = frame[1];
    frame[1] = 0x1234;
    calls += n;
    frame[1] = saved;
    return n;
}

int main(void) {
    int result = recursive(4);
    qsort(numbers, 3, sizeof *numbers, compare);
    signal(SIGUSR1, handler);
    result += interrupted(2);
    result += smash(1);
    printf("%d %d\n", result, numbers[0]);
    return 0;
}

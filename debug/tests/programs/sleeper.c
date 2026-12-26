// Ends with 0 only if nobody disturbed its sleep.
#include <stdio.h>
#include <time.h>

int main(void) {
    puts("sleeping");
    fflush(stdout);
    struct timespec t = {2, 0};
    if (nanosleep(&t, NULL) != 0) return 1;
    return 0;
}

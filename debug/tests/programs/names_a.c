// Two functions with the same name, in two files. This one includes the other, compiled on its own.
#include <stdio.h>

static int helper(int x) {
    return x + 1;
}

int other(int x);

int main(void) {
    printf("%d %d\n", helper(1), other(1));
    return 0;
}

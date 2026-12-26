#include <stdio.h>

static int counter;

static int leaf(int n) {
    counter += n;
    return n + 1;
}

static int recursive(int n) {
    if (n == 0)
        return 0;
    int below = recursive(n - 1);
    return below + leaf(n);
}

static void nothing(void) {
}

static int two_calls(int a) {
    int x = leaf(leaf(a));
    nothing();
    for (int i = 0; i < 2; i++)
        x += leaf(i);
    return x;
}

int main(void) {
    int a = two_calls(3);
    int b = recursive(2);
    printf("%d %d\n", a, b);
    if (a > b) {
        a = b;
    } else {
        b = a;
    }
    while (a > 0)
        a--;
    return 0;
}

#include <stdio.h>

struct two { long p, q; } pair = {1, 2};
double grid[64][64][64];

__attribute__((noinline)) void copy(long value) {
    __asm__ volatile("movq %0, %%xmm0\n\tpunpcklqdq %%xmm0, %%xmm0\n\tmovups %%xmm0, %1" : : "r"(value), "m"(pair) : "xmm0", "memory");
}

void stop_here(void) { }

int sum(int n, int m[n][n]) {
    int result = 0;
    for (int i = 0; i < n; i++) result += m[i][i];
    stop_here();
    return result;
}

int main(void) {
    int m[3][3] = {{0, 10, 20}, {30, 40, 50}, {60, 70, 80}};
    _Float128 quad = 1.5, tenth = 0.1Q;
    long double huge = 0x1p2000L, tiny = 0x1p-2000L, low = 0x1p-1015L, plain = 0.5L;
    copy(7);
    printf("%d\n", sum(3, m));
    return quad + tenth + huge + tiny + low + plain > 0 ? 0 : 1;
}

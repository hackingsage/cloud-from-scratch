#include <signal.h>
#include <stdio.h>

static volatile int count;
static void on_trap(int number) { (void)number; count++; }

int main(void) {
    signal(SIGTRAP, on_trap);
    __asm__("int3");
    __asm__("int3");
    printf("handled %d\n", count);
    return 0;
}

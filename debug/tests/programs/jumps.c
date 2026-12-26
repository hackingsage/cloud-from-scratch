#include <setjmp.h>
#include <stdio.h>

static jmp_buf back;

static void thrower(int n) {
    if (n > 0)
        longjmp(back, n);
}

int main(void) {
    if (setjmp(back) == 0) {
        thrower(1);
        puts("never");
    }
    puts("landed");
    return 0;
}

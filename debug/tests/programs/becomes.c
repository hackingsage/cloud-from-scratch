#include <stdio.h>
#include <unistd.h>

int main(int argc, char **argv) {
    printf("before\n");
    fflush(stdout);
    if (argc > 1) execv(argv[1], argv + 1);
    return 9;
}

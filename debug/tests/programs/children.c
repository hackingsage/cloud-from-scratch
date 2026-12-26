// children fork | system | vfork
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

int visits;

__attribute__((noinline)) void visit(void) { visits++; }

int main(int argc, char **argv) {
    int status = -1;
    visit();
    if (argc > 1 && !strcmp(argv[1], "fork")) {
        pid_t child = fork();
        if (child == 0) {
            for (int i = 0; i < 10; i++) visit();
            _exit(visits == 11 ? 0 : 1);
        }
        waitpid(child, &status, 0);
    } else if (argc > 1 && !strcmp(argv[1], "system")) {
        status = system("true");
    } else {
        pid_t child = vfork();
        if (child == 0) {
            visit(); // in our memory!
            _exit(0);
        }
        waitpid(child, &status, 0);
    }
    printf("child said %d\n", status);
    fflush(stdout);
    visit();
    return 0;
}

// fork in a program where another library has fork handlers too. Uses plain malloc: start it with LD_PRELOAD.
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

void foreign_work(void);
static _Atomic bool stop;

static void *work(void *unused) {
    foreign_work();
    return unused;
}

static void *churn(void *unused) { // every new thread asks for a heap, while the other library holds its lock
    while (!stop) {
        pthread_t t;
        if (pthread_create(&t, NULL, work, NULL) == 0) pthread_join(t, NULL);
    }
    return unused;
}

static void *fork_once(void *unused) { // from a thread that has no heap yet
    (void)unused;
    int status;
    pid_t pid = fork();
    if (pid == 0) _exit(0);
    waitpid(pid, &status, 0);
    return (void *)(long)(pid < 0 || status != 0);
}

static void too_late(int unused) {
    (void)unused;
    if (write(2, "forks: hangs\n", 13) < 0) {}
    kill(0, SIGKILL); // the children too, because one of them may be what hangs
}

int main(void) {
    setpgid(0, 0); // so that kill(0) reaches only us and our children
    signal(SIGALRM, too_late);
    alarm(20);
    pthread_t t[4], f;
    for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, churn, NULL);
    for (int i = 0; i < 1000; i++) {
        void *failed;
        pthread_create(&f, NULL, fork_once, NULL);
        pthread_join(f, &failed);
        if (failed) return 1;
    }
    stop = true;
    for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    puts("foreign_fork_handlers     ok");
}

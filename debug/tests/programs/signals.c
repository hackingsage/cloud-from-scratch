// signals two: waits in here() while others send signals.    signals timer: a timer interrupts it all the time.
// signals wait: until both signals have come.
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/time.h>
#include <unistd.h>

static volatile int first, second, value, sender_ok;
static volatile long ticks, work;

static void on_first(int number) { first += number > 0; }
static void on_second(int number) { second += number > 0; }
static void on_queued(int number, siginfo_t *info, void *context) {
    (void)number, (void)context;
    value = info->si_value.sival_int;
    sender_ok = info->si_code == SI_QUEUE;
}
static void tick(int number) {
    ticks += number > 0;
}

__attribute__((noinline)) void here(void) { work++; }

static long lines(void) {
    long a = 1;
    a += work;
    a *= 3;
    a -= 2;
    a ^= 5;
    return a;
}

int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";
    signal(SIGUSR1, on_first);
    signal(SIGUSR2, on_second);
    signal(SIGALRM, tick), signal(SIGBUS, tick);
    sigaction(SIGRTMIN, &(struct sigaction){.sa_sigaction = on_queued, .sa_flags = SA_SIGINFO}, NULL);
    if (!strcmp(mode, "timer")) setitimer(ITIMER_REAL, &(struct itimerval){{0, 300}, {0, 300}}, NULL);
    if (!strcmp(mode, "wait")) while (!first || !second) usleep(1000);
    here();
    long sum = 0;
    for (int i = 0; i < 3; i++) sum += lines();
    here();
    printf("first %d second %d value %d sender %d sum %ld\n", first, second, value, sender_ok, sum);
    return 0;
}

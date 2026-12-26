// Starts new threads all the time, until somebody ends it, or for a minute.
#include <pthread.h>
#include <time.h>

static void *nothing(void *unused) { return unused; }

int main(void) {
    time_t end = time(NULL) + 60;
    while (time(NULL) < end) {
        pthread_t t[4];
        for (int i = 0; i < 4; i++) pthread_create(&t[i], NULL, nothing, NULL);
        for (int i = 0; i < 4; i++) pthread_join(t[i], NULL);
    }
    return 0;
}

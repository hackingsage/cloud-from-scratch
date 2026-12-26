// Stands for any library with a lock and fork handlers of its own. It knows nothing about our allocator.
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

static void use_memory(void) {
    char *p = malloc(100);
    memset(p, 1, 100);
    free(p);
}

void foreign_work(void) { // allocates while it holds its lock
    pthread_mutex_lock(&lock);
    use_memory();
    pthread_mutex_unlock(&lock);
}

static void before(void) { pthread_mutex_lock(&lock); }
static void parent(void) { pthread_mutex_unlock(&lock); }
static void child(void) {
    pthread_mutex_init(&lock, NULL);
    use_memory();
}
__attribute__((constructor)) static void start(void) { pthread_atfork(before, parent, child); }

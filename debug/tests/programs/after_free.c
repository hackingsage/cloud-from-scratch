#include <stdio.h>
#include <stdlib.h>

struct session {
    long user;
    long visits;
};

static struct session *last;

static void end(struct session *s) {
    free(s);
}

static void statistics(void) {
    last->user = 7;
}

int main(void) {
    struct session *s = malloc(sizeof *s);
    s->user = 1;
    s->visits = 0;
    last = s;
    end(s);
    statistics();
    struct session *a = malloc(sizeof *a), *b = malloc(sizeof *b);
    printf("%d\n", a == b);
    return 0;
}

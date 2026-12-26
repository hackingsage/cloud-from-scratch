#include <stdio.h>
#include <stdlib.h>

struct pair { long first, second; };
struct item { int id; double weight; struct item *next; };

volatile int sink;

__attribute__((noinline)) double average(const struct item *list, int *count) {
    double sum = 0;
    int n = 0;
    for (const struct item *i = list; i; i = i->next) {
        double weight = i->weight * 2;
        sum += weight;
        n++;
    }
    *count = n;
    return n ? sum / n : 0;
}

__attribute__((noinline)) struct pair split(long value, long by) {
    struct pair p = {value / by, value % by};
    if (p.second > 3) {
        long more = p.second * 7;
        sink = (int)more;
        p.first += more;
    }
    sink = (int)p.first;
    return p;
}

__attribute__((noinline)) unsigned hash(const char *text) {
    unsigned h = 5381;
    int length = 0;
    while (*text) {
        char c = *text++;
        h = h * 33 + (unsigned char)c;
        length++;
    }
    sink = length;
    return h ^ (unsigned)length;
}

int main(int argc, char **argv) {
    struct item *list = NULL;
    for (int i = 0; i < 4; i++) {
        struct item *new = malloc(sizeof *new);
        new->id = i;
        new->weight = i * 1.5 + argc;
        new->next = list;
        list = new;
    }
    int count = 0;
    double mean = average(list, &count);
    struct pair p = split(1234 + argc, 10);
    unsigned h = hash(argv[0][0] ? "some text" : "other");
    printf("%f %d %ld %ld %u\n", mean, count, p.first, p.second, h);
    while (list) {
        struct item *next = list->next;
        free(list);
        list = next;
    }
    return 0;
}

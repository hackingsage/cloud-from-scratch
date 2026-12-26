// What all test programs share.
#pragma once
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../api.h"

#define CHECK(ok, ...)                                                                                                 \
    do {                                                                                                               \
        if (!(ok)) {                                                                                                   \
            fprintf(stderr, "%s:%d: %s: ", __FILE__, __LINE__, #ok);                                                   \
            fprintf(stderr, "" __VA_ARGS__);                                                                           \
            fputc('\n', stderr);                                                                                       \
            _exit(1);                                                                                                  \
        }                                                                                                              \
    } while (0)

// "VmRSS" is the memory in use now, "VmHWM" the most it has ever been. In KiB.
static inline long memory_kib(const char *what) {
    char line[256];
    long kib = -1;
    FILE *f = fopen("/proc/self/status", "r");
    while (f && fgets(line, sizeof line, f))
        if (!strncmp(line, what, strlen(what))) kib = strtol(line + strlen(what) + 1, NULL, 10);
    if (f) fclose(f);
    return kib;
}

struct test { const char *name; void (*run)(void); };

// Runs all tests, or the ones named on the command line.
static inline int run_tests(const struct test *tests, size_t count, int argc, char **argv) {
    int ran = 0;
    for (size_t i = 0; i < count; i++) {
        int wanted = argc < 2;
        for (int a = 1; a < argc; a++) wanted |= !strcmp(argv[a], tests[i].name);
        if (!wanted) continue;
        printf("%-26s", tests[i].name);
        fflush(stdout);
        tests[i].run();
        puts("ok");
        ran++;
    }
    return ran == 0; // a misspelled name must not look like success
}

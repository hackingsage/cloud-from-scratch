#include <limits.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

enum color { RED, GREEN = 5, BLUE };
enum flags { READ = 1, WRITE = 2, RUN = 4 };
enum below { LOW = -3, HIGH = 3 };
typedef unsigned long big;
struct point { int x, y; };
struct opaque; // described in another file only
struct opaque *make_opaque(void);

union number { int whole; float part; unsigned char bytes[4]; };

struct everything {
    struct point corner;
    const char *name;
    struct everything *next;
    enum color color;
    unsigned small : 3;
    signed int minus : 5;
    unsigned long wide : 40;
    union { int inner_a; char inner_b; };
    double weights[3];
    int (*call)(int);
    bool yes;
};

int global = 42;
static short file_only = -7;

static int triple(int x) { return x * 3; }

void stop_here(void) { global++; }

int main(void) {
    char c = 'A', newline = '\n', minus = -1;
    unsigned char uc = 200;
    signed char sc = -100;
    short s = SHRT_MIN;
    unsigned short us = USHRT_MAX;
    int i = INT_MIN;
    unsigned u = UINT_MAX;
    long l = LONG_MIN;
    big ul = ULONG_MAX;
    __int128 huge = (__int128)1 << 100;
    bool t = true, f = false;
    float fl = 0.1f;
    double d = -2.5e300, tiny = 1e-20, whole = 3;
    long double ld = 1.5L;
    enum color blue = BLUE, nothing = (enum color)77;
    enum flags both = READ | RUN, odd = (enum flags)(WRITE | 8);
    enum below low = LOW;
    const volatile int fixed = 9;
    int matrix[2][3] = {{1, 2, 3}, {4, 5, 6}};
    char text[10] = "tab\there";
    const char *string = "say \"hi\"\n", *none = 0;
    void *anything = &i;
    int *to_int = matrix[1];
    int **twice = &to_int;
    int (*function)(int) = triple;
    union number n = {.part = 1.0f};
    struct point points[2] = {{1, -1}, {2, -2}};
    struct everything last = {.name = "last", .color = GREEN, .small = 5, .minus = -9, .wide = 1UL << 39, .weights = {0.5, 0, 1e9}};
    struct everything all = {.corner = {3, 4}, .name = "first", .next = &last, .call = triple, .yes = true, .inner_a = 66};
    struct opaque *hidden = make_opaque();
    stop_here();
    printf("%p%p%p%p%p%p%p%p", (void *)&all, (void *)&n, (void *)points, anything, (void *)twice, (void *)text, (void *)string, (void *)hidden);
    printf("%d%d%d%d%d%d%d%d%d%d", c, newline, minus, uc, sc, s, us, i, t, f);
    printf("%u%lu%lu%f%f%f%f%Lf%d%d%d%d%d%d%p%d%d", u, (big)l, ul, fl, d, tiny, whole, ld, blue, nothing, both, odd, low, fixed, (void *)none, function(1), file_only);
    printf("%d\n", (int)(huge >> 100));
    { int i = 5, only_inside = 6; stop_here(); printf("%d%d\n", i, only_inside); }
    return 0;
}

// The examples of the chapter "Just Enough C". Compile and run:  gcc -std=gnu11 -Wall -o /tmp/c just_enough.c && /tmp/c
#include <assert.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static void pointers(void) {
    // ANCHOR: pointers
    int count = 5;
    int *p = &count;  // p holds the address of count
    *p = 6;           // write to what p points at
    assert(count == 6);

    int numbers[3] = {10, 20, 30};
    int *second = numbers + 1; // one int further, so 4 bytes, not 1
    assert(*second == 20);
    assert((char *)second - (char *)numbers == 4); // a char is one byte
    // ANCHOR_END: pointers
}

// ANCHOR: struct
struct node {
    int value;
    struct node *next;
};
// ANCHOR_END: struct

static void structs(void) {
    // ANCHOR: arrow
    struct node last = {.value = 2, .next = NULL};
    struct node first = {.value = 1, .next = &last};
    struct node *n = &first;
    n = n->next; // the same as (*n).next
    assert(n->value == 2);
    // ANCHOR_END: arrow
    // ANCHOR: layout
    assert(offsetof(struct node, value) == 0);
    assert(offsetof(struct node, next) == 8); // not 4: a pointer wants an address that divides by 8
    assert(sizeof(struct node) == 16);
    // ANCHOR_END: layout
}

static void casts(void) {
    // ANCHOR: casts
    _Alignas(16) char memory[64];
    memset(memory, 0, sizeof memory);
    struct node *n = (struct node *)memory; // "trust me, there's a node here"
    n->value = 7;
    assert(memory[0] == 7);

    uintptr_t address = (uintptr_t)n; // now it's a number, and we can calculate with it
    assert(address % 16 == 0);
    // ANCHOR_END: casts
}

static void bits(void) {
    // ANCHOR: bits
    uint64_t set = 0;
    set |= 1UL << 3;              // switch bit 3 on
    set |= 1UL << 5;
    assert(set >> 5 & 1);         // is bit 5 on?
    assert(__builtin_ctzl(set) == 3); // count trailing zeros: the lowest bit that's on
    set &= set - 1;               // switch the lowest one off
    assert(set == 1UL << 5);

    size_t n = 70;
    assert(((n + 15) & ~15UL) == 80); // round up to a multiple of 16
    // ANCHOR_END: bits
}

// ANCHOR: macro
#define TWICE(x) ((x) * 2)
#define API(name) a_##name // ## glues two words together
static int API(seven)(void) { return 7; } // so this is called a_seven
// ANCHOR_END: macro

static void atomics(void) {
    // ANCHOR: atomics
    static _Atomic int visitors;
    atomic_fetch_add(&visitors, 1); // no other thread can get in between

    int seen = atomic_load(&visitors);
    // Write 100, but only if it's still what we saw. If it isn't, `seen` gets the new value, and we could try again.
    if (atomic_compare_exchange_strong(&visitors, &seen, 100)) assert(visitors == 100);
    // ANCHOR_END: atomics
}

int main(void) {
    pointers();
    structs();
    casts();
    bits();
    assert(TWICE(1 + 2) == 6 && a_seven() == 7);
    atomics();
    puts("everything in the chapter is true");
}

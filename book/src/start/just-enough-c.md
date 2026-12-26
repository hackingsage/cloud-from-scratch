# Just Enough C

You know Rust or Go, and you have to *read* C. That takes one chapter. All examples are in `book/code/just_enough.c`, and they run.

C is a small language. What makes it hard isn't what it has, but what it lacks: nobody checks anything.

## Pointers

```c
{{#include ../../code/just_enough.c:pointers}}
```

`&` takes an address and `*` follows it, as in Go and Rust. New is that you can *calculate* with pointers. `numbers + 1` is the next `int`, not the next byte. If you want to count in bytes, turn the pointer into a `char *` first. An allocator does that all the time.

A `void *` is an address without a type. That's what `malloc` returns: "here are some bytes, do with them what you like".

## Structs

```c
{{#include ../../code/just_enough.c:struct}}
```

```c
{{#include ../../code/just_enough.c:arrow}}
```

`n->next` is what `n.next` is in Go: follow the pointer, and take the field.

> [!IMPORTANT]
> **Pause and predict**
>
> An `int` has 4 bytes and a pointer has 8. How many bytes does `struct node` have?

```c
{{#include ../../code/just_enough.c:layout}}
```

**Sixteen**, because the compiler leaves a gap of 4 bytes. Processors like values at addresses that divide by the value's size. That's called **alignment**, and it will follow us through the whole part.

## Casts

```c
{{#include ../../code/just_enough.c:casts}}
```

This is the heart of an allocator. It gets bytes, and says "from here on, this is a struct". Rust would make you write `unsafe` around it. In C, all code is like that.

## Bits

```c
{{#include ../../code/just_enough.c:bits}}
```

Read the last line twice, because it's everywhere in systems code. `~15UL` has all bits on except the lowest four. So `& ~15UL` rounds *down* to a multiple of 16. If we add 15 first, it rounds *up*. It only works for powers of two.

## The preprocessor

```c
{{#include ../../code/just_enough.c:macro}}
```

Lines with `#` are handled before the compiler sees anything, by plain replacement of text. Our allocator uses `API(malloc)`, so that the same code is called `malloc` in the library and `a_malloc` in the tests.

## Atomics

```c
{{#include ../../code/just_enough.c:atomics}}
```

The second one is **compare and exchange**: "write this, but only if nobody has changed it since I looked". Almost everything that several threads do without a lock is built from it. Go has it as `CompareAndSwap`, and Rust as `compare_exchange`. Like Rust, C also takes a *memory order*. We'll meet that [when we need it](../alloc/threads.md).

## What nobody checks

- Reading beyond the end of an array
- Using memory after `free`
- Freeing something twice
- A signed number that grows too large

None of these gives you an error message. The standard calls them **undefined behaviour**: the program may do anything. Often it does the right thing for years. Rust was invented because of this list, and Go checks the first one while it runs and takes the next two away from you.

> [!WARNING]
> **Common mistake: "it works, so it's correct"**
>
> In C, a wrong program that prints the right answer is completely normal. So we never trust a test that simply passes. We fill memory with patterns, check them later, and break our own code to see whether the tests notice.

## Exercises

1. What's `sizeof` of a struct with a `char`, a pointer, and another `char`, in this order? Can you reorder the fields to make it smaller?
2. Write an expression that is true if `n` is a power of two. Use the trick that switches the lowest bit off. What does it say about 0?

<details>
<summary><b>Solutions</b></summary>

1. 24: one byte and a gap of 7, then 8, then one byte and a gap of 7 again, because the *next* struct in an array must be aligned too. With both `char`s at the end, it's 16. Rust reorders fields by itself. C and Go never do.
2. `(n & (n - 1)) == 0`. A power of two has exactly one bit, and without it nothing is left. It's true for 0 as well, which is wrong, so you need `n && ...`. Our `memalign` checks exactly that.

</details>

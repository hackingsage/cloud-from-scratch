# One Free List

> **Source:** `alloc/simple.c` · **You'll learn:** what an allocator must remember, headers, joining neighbours, and why every block is aligned to 16.

Linux sells memory by the page, and each trip costs. Programs want 24 bytes, a million times per second. An allocator is the shop in between: it buys wholesale and sells retail.

## What do we have to remember?

> [!IMPORTANT]
> **Pause and predict**
>
> `malloc(100)` is told the size. `free(p)` gets only an address. How does `free` know how many bytes come back?

Somebody has to write it down. The oldest trick is to write it *right in front of the block*, where the program doesn't look:

```c
{{#include ../../../alloc/simple.c:header}}
```

```text
        +----------------+------------------------------+
        | size  |  next  |  the block                   |
        +----------------+------------------------------+
        ^                ^
        h                what malloc returns: h + 1
```

`h + 1` isn't one byte further, but one *header* further, so 16 bytes. And `free` goes back the same way.

## Why 16?

The C standard says that a block from `malloc` must be good for any type. The largest ones, such as the 16-byte vectors of the processor, want an address that divides by 16. If it doesn't, some instructions stop the program. So everything here is a multiple of 16: the headers, the sizes, and with them all addresses.

That has a price. `malloc(1)` costs 32 bytes: 16 for the header, and 16 for a block of one byte.

## Take

Free blocks form a list. The `next` field is only used while a block is free, so the list costs nothing extra. To allocate, we walk along until something is large enough, and cut off the rest:

```c
{{#include ../../../alloc/simple.c:take}}
```

If you know linked lists from a course, `struct header **link` may look strange. It isn't a pointer to a node but to *the place that points to the node*. That's either `free_list` itself or the `next` field of the one before. So "remove this node" is `*link = h->next`, and the first node needs no special case.

If nothing fits, `malloc` buys at least 1 MiB more from Linux, puts it into the list as one large free block, and tries again:

```c
{{#include ../../../alloc/simple.c:malloc}}
```

## Give

> [!IMPORTANT]
> **Pause and predict**
>
> A program allocates a thousand blocks of 100 bytes, frees them all, and then asks for 50,000 bytes. If `free` only puts each block back into the list, what happens?

There are 100,000 free bytes and none of them help, because they're a thousand separate pieces. So `free` joins a block with its neighbours, if they're free too. For that it must find them quickly, and that's why the list is sorted by address:

```c
{{#include ../../../alloc/simple.c:give}}
```

Follow the three cases with a pencil: the block touches the one after it, the one before it, or both. When it's both, three pieces become one, and it happens without any extra code. Can you see why?

> [!WARNING]
> **Common mistake: `realloc` that loses the block**
>
> If `realloc` finds no memory, it returns `NULL`, and the **old block must still be there**. Programs that write `p = realloc(p, more)` lose it anyway, because they've just overwritten their only pointer. But that's their mistake. If *we* freed it, it would be ours. The test `too_big` checks it.

## It works

```bash
cd alloc && make test-simple
```

This runs single checks, and then twenty random programs with a million calls each. Every block gets its own pattern, and it's checked before it's freed. If two blocks overlapped by a single byte, one would destroy the other's pattern.

So we have a correct allocator in about 150 lines. You could stop here. Many small devices use something very much like it.

> [!NOTE]
> **What could be different**
>
> - **First fit** takes the first block that's large enough. **Best fit** looks for the one that fits most closely. It sounds better, but has to look at everything, and it leaves slivers that are too small for anybody.
> - **A size at both ends** of each block lets you find the neighbour *before* you without a sorted list. Donald Knuth described it in the 1960s, and glibc still does it today.

## Exercises

1. `malloc(0)` gives you a block without a single byte. Still, two of them have different addresses, and both can be freed. Which line of code takes care of that?
2. Remove the joining with the block *before* (the `else if` in `give`), and run `make test-simple`. Do the tests notice? Should they?
3. Why does `free` have to take the lock, when it only puts back a block that belongs to nobody else?

<details>
<summary><b>Solutions</b></summary>

1. None, and that's the nice part. The header alone takes 16 bytes, so the next block's address is at least 16 higher. The address of an empty block is where the next *header* starts, but nobody may write there, because it has no bytes.
2. They stay green. But look at the clock: when I tried it, they took 68 seconds instead of 19, because the list fills up with small pieces, and every search walks past them. "Correct" and "good" are different things. For the second one you have to *measure*, and that's the next chapter.
3. The block is ours alone, but the *list* belongs to all threads. Two threads that change `next` fields at the same time can lose half of the list.

</details>

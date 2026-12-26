# Pages, Segments and Size Classes

> **Source:** `alloc/internal.h`, `alloc/segment.c`, `alloc/alloc.c` · **You'll learn:** size classes, how to find a block's data without a header, giving memory back, and how to divide without dividing.

The free list had two problems: holes that fit nobody, and a search that gets longer and longer. (The third, the lock, waits for the [next chapter](threads.md).) One idea solves both:

> **Blocks of the same size live together.**

If a page holds only blocks of 1,024 bytes, any free one fits perfectly. There's nothing to search, nothing to cut and nothing to join.

## Size classes

We can't have a page for every possible size, so we round up:

```c
{{#include ../../../alloc/internal.h:classes}}
```

The steps grow with the size. Between 128 and 256 they're 16 bytes apart, between 256 and 512 they're 32 apart, and so on: always eight steps until the size has doubled. So above 128 bytes, at most one ninth or so of the size is wasted, and 80 classes cover everything up to 64 KiB.

> [!IMPORTANT]
> **Pause and predict**
>
> Why does the code look at `size - 1`, and not at `size`?

Because a size that fits *exactly* must not end up in the next class. 256 has its highest bit one place further left than 255. With `size - 1`, both 255 and 256 land in the class of 256, and 257 is the first that doesn't. The test `classes` tries every size from 1 to 65,536, which takes less time than thinking about whether it's needed.

## Three layers

```text
segment, 4 MiB, from Linux
+--------+--------+--------+--------+---     ---+--------+
| page 0 | page 1 | page 2 | page 3 |    ...    | page 63|     64 KiB each
| (data  | 1024   | 48     | not    |           |        |
| about  | bytes  | bytes  | used   |           |        |
| us)    | each   | each   | yet    |           |        |
+--------+--------+--------+--------+---     ---+--------+
```

- A **segment** is what we buy from Linux: 4 MiB at once.
- A **page** is a piece of it that holds blocks of one class. (Ours have 64 KiB. Don't confuse them with the 4 KiB pages of the processor. The word is just as overused in mimalloc, which we follow here.)
- Blocks of more than 8 KiB get larger pages, of 512 KiB. And blocks of more than 64 KiB get a segment for themselves.

## Where did the header go?

There are no headers in front of the blocks any more. A thousand blocks of 16 bytes take 16,000 bytes. So once more: how does `free` know the size?

> [!IMPORTANT]
> **Pause and predict**
>
> All blocks in a page have the same size, so it's enough to find the *page*. All you have is the address of a block. Segments have 4 MiB. What would you have to know about a segment's address, to find it from any address inside?

That it's a multiple of 4 MiB. Then clearing the low 22 bits of *any* address inside gives you the start of the segment, and there's our data. It costs one instruction.

Linux doesn't align to 4 MiB, only to 4 KiB. So we ask for too much and cut off the ends:

```c
{{#include ../../../alloc/segment.c:new}}
```

The first page of each segment holds the `struct segment`, with one `struct page` for each page:

```c
{{#include ../../../alloc/internal.h:page}}
```

## Is this address even ours?

`free(p)` would clear the low bits and read what's there. If `p` isn't from us, that place may not exist, and the program dies somewhere inside our code with a confusing message. We'd like to say what's wrong. So there's a map:

```c
{{#include ../../../alloc/segment.c:map}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> That's an array of 4 MiB in every program that uses us, even in `true`, which does nothing. Isn't that terribly wasteful?

It isn't, for the reason that you saw in the [first chapter](pages.md). An array of zeros doesn't exist until somebody writes to it. A program with segments in two places has two pages of this array, so 8 KiB. *Addresses* are free.

## The fast way

Now the reason for all this. A `malloc` that finds a free block in its page:

```c
{{#include ../../../alloc/alloc.c:alloc_small}}
```

Look up the page of this class, take the first block, and count. There's no search and no lock. (`my_heap` is explained in the next chapter.)

Everything rare is in `alloc_slow`: this page is full, or there's none yet.

```c
{{#include ../../../alloc/alloc.c:alloc_slow}}
```

Two details are worth a second look.

**Full pages leave the list.** Otherwise we'd walk past them every time. But who puts them back? `free` does, when the first block returns:

```c
{{#include ../../../alloc/alloc.c:free_local}}
```

**New pages have no free list.** We could write one through all 64 KiB at the start, block by block. But that would touch all of the memory, so Linux would have to provide it, even if the program only wants three blocks. So we only remember how many we've handed out (`carved`).

## Dividing without dividing

A program may call `free(p + 16)` by mistake. We can notice: the distance from the start of the page must divide by the block size. But a division takes a processor much longer than any other calculation here, and it would be in *every* `free`. So look at this:

```c
{{#include ../../../alloc/alloc.c:find_page}}
```

`magic` is 2⁶⁴ divided by the block size, rounded up. Let's try it with a small number. Take a machine that counts to 1,000 and then starts again at 0, and blocks of 8 bytes, so `magic` = 125:

```text
 16 × 125 = 2000  ->    0    divides: the result is less than 125
 17 × 125 = 2125  ->  125    doesn't
 20 × 125 = 2500  ->  500    doesn't
 24 × 125 = 3000  ->    0    divides
```

The multiplication throws away the whole part, and leaves the *fraction*. If the fraction is almost nothing, the number divides. That's one multiplication and one comparison. The trick is by Daniel Lemire, Owen Kaser and Nathan Kurz, and compilers do something like it when you divide by a constant.

And if a page isn't in use, `magic` is 0. Then nothing is less than it, and the same comparison finds that mistake too.

## Large blocks

A block of more than 64 KiB gets a segment of its own. In the first version, `free` gave it straight back to Linux. That's simple, and it was **600 times slower than glibc** for a program that allocates, touches and frees 66,000 bytes in a loop: 27,000 ns instead of 46. The mapping isn't even the worst part. Every page is new again, so there's a page fault for each 4 KiB.

My benchmark hadn't noticed. It stopped at 32 KiB, and a reviewer asked about the rest. Now each thread keeps up to 16 of these, together at most 16 MiB, and the loop takes about 48 ns, as with glibc:

```c
{{#include ../../../alloc/alloc.c:huge}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Until then, `calloc` could skip the clearing for large blocks. Why is that wrong now, and what would the program see?

The block may be one that was used before, with old data in it. So the segment remembers `used_before`. This is how caches work in general: they make things fast, and break an assumption somewhere else.

## Giving it back

```c
{{#include ../../../alloc/alloc.c:page_release}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Why don't we return a segment as soon as it's empty? Think of a program that allocates one block and frees it, again and again.

It would map and unmap 4 MiB each time, at the cost that we measured in the first chapter. So one empty page per class and one empty segment stay. You'll meet this in every system that rents something expensive, such as threads, connections or virtual machines: *don't give back the last one*.

> [!NOTE]
> **What could be different**
>
> - **Keep the header.** Then blocks of any size could live next to each other. glibc does it, and pays 8 bytes or more for each block.
> - **Return single pages.** An empty page in a segment that's still in use keeps its memory in our version. `madvise(MADV_DONTNEED)` would give it back without unmapping. jemalloc and mimalloc do such things, but only after a while, because the memory is often needed again right away. It's marked as a `shortcut:` in the code.

> [!WARNING]
> **Common mistake: "`free` lowers the memory use"**
>
> People watch a server in `top`, see that memory doesn't go down after the peak, and look for a leak. Often there's none. The allocator just keeps what it has, or a single living block holds on to a whole segment. In our case, one block of 16 bytes can keep 4 MiB alive.

## Exercises

1. How many blocks of 100 bytes fit into one page? How much of the page is lost, and to what?
2. Aligned memory: `aligned_alloc(4096, 100)` must return an address that divides by 4,096. Read `memalign` in `alloc.c`. Why is it enough to take a block of 4,096 bytes?
3. In `alloc_slow`, delete the line `page->full = true;`, and run `make test-real`. Explain what you see.

<details>
<summary><b>Solutions</b></summary>

1. 100 is rounded up to the class of 112. 65,536 / 112 is 585.1, so 585 blocks. 16 bytes at the end are lost, and 585 × 12 = 7,020 bytes to the rounding.
2. Pages of 64 KiB start at multiples of 64 KiB, because segments are aligned and pages all have the same size. Blocks of 4,096 bytes start at multiples of 4,096 in there. So all their addresses divide by 4,096. It only works for powers of two, and that's why `memalign` rounds the size up to one.
3. The page has left the list, but `free_local` doesn't know that. So it never comes back, and its free blocks are lost. `out_of_memory` notices first: it frees half of everything, asks again, and gets nothing.

</details>

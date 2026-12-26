# A Heap for Every Thread

> **Source:** `alloc/alloc.c`, `alloc/tests/threads.c` · **You'll learn:** why sharing is slow, thread-local storage, a list without a lock, an ordering that you must not get wrong, and what happens when threads end.

We could put one lock around everything from the last chapter. It would be correct, and with 16 threads it would be slow, as we've [measured](going-wrong.md). A faster lock doesn't help much. As long as all threads write to the same few bytes, those bytes travel from processor to processor.

The way out is one that you'll meet again and again: **don't share**.

## Everybody gets their own

```c
{{#include ../../../alloc/internal.h:heap}}
```

Each thread has a heap of its own, with its own pages. While it allocates and frees its own blocks, it doesn't need to ask anybody.

The variable that says which heap is mine must be different in each thread. That's **thread-local storage**, and in C it's the word `__thread`:

```c
{{#include ../../../alloc/alloc.c:my_heap}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Why does a new thread start with an *empty heap* that all of them share, and not simply with `NULL`?

With `NULL`, each `malloc` would have to ask first, "do I have a heap?". That's one more question, a billion times, for something that happens once. The empty heap has no pages. So the fast way finds nothing, as it often does, and goes to `alloc_slow`. Only that one asks. Nobody ever writes to `no_heap`, so sharing it is harmless.

## A block goes abroad

Then thread B frees a block that thread A allocated. That's completely normal: A reads a request, and B answers it and throws it away.

> [!IMPORTANT]
> **Pause and predict**
>
> B could simply put the block into *its own* heap. It would even be fast. What goes wrong in a program where A only allocates and B only frees?

B's heap grows without end, and A buys more and more from Linux. That's called *blowup*, and real allocators have had it. So a block must go back to **where it came from**.

But B can't touch A's list, since A uses it without a lock. So each page has a second list, `remote`, only for blocks from others:

```c
{{#include ../../../alloc/alloc.c:free_remote}}
```

The first loop is the *compare and exchange* from [Just Enough C](../start/just-enough-c.md). Look at the first block, point ours at it, and then: "make ours the first, but only if the first is still the one I saw". If somebody was faster, we try again with the new one. Nobody ever waits for anybody who's asleep.

> [!NOTE]
> **"But what about ABA?"**
>
> You may have heard that such lists are dangerous. The first block is taken away, something else happens, the same block comes back, and the exchange succeeds although everything has changed. That only happens if you take away *single* blocks. The owner always takes the **whole list** at once. That's why there's only pushing and emptying here, and no problem.

## How does the owner find out?

A has a thousand pages. It would be slow to look at each one's `remote` list. So B says which page has something, on a second list of the same kind that belongs to the heap: `pending`.

It only needs to do that if `remote` was empty before. Otherwise whoever came first has told A already. A thousand frees into the same page cost only one message.

When A runs out of blocks of a class, it collects:

```c
{{#include ../../../alloc/alloc.c:heap_collect}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> The comment insists on an order: first read `pending_next`, then empty `remote`. Take a pencil and swap the two. What could happen in between?

1. A empties `remote`.
2. B frees another block of this page. It finds `remote` empty, so it puts the page into `pending` again, and **overwrites `pending_next`** for that.
3. A now reads `pending_next`, and follows the *new* list instead of its own.

The rest of A's old list is gone, and its pages will never be collected. In the worst case A walks in circles. We planted exactly this mistake. Once the test showed growing memory, and another time it never ended.

Between two lines of code, anything can happen. If you remember one sentence from this chapter, take that one.

## Can the page disappear?

After B has pushed its block, it still writes to the page and to the heap. What if A releases the page just then, or gives the whole segment back to Linux?

It can't, and the reason is a chain. A page is only released when no block is in use. B's block **still counts as used** until A collects it. A only collects pages that are in `pending`. And the page gets there with B's very last step.

And the heap? Heaps are never freed at all, as you'll see next.

> [!NOTE]
> **What the memory orders say**
>
> `memory_order_release` means: "whoever sees this also sees everything that I wrote before". B writes `b->next` and then releases. A takes the list with `acquire`, and so finds a valid `next` in each block. Without the pair, the processor or the compiler could swap the two, and A could follow a pointer that isn't written yet. On Intel and AMD you'd hardly ever notice. On ARM you would. It's the same model as Rust's `Ordering`.

## When a thread ends

The heap is still there, and so are blocks that others use. So it goes into a line and waits for the next thread that needs one:

```c
{{#include ../../../alloc/alloc.c:idle}}
```

```c
{{#include ../../../alloc/alloc.c:heap_get}}
```

The C library calls `heap_retire` when a thread ends, because we registered it with `pthread_key_create`. A server that starts a thread for each request would otherwise leave a heap behind each time. In our planted mistake without this, 20,000 short threads needed 4 GB.

There's one gap left. Say that 16 workers end, and then their blocks are freed by the main thread. The blocks wait in heaps without an owner. That's why `page_new` looks into one waiting heap before it buys a new segment. And if Linux has nothing left, we look into *all* of them before we say no:

```c
{{#include ../../../alloc/alloc.c:collect_all}}
```

The first version said no too early. All blocks were free again, and `malloc` still returned `NULL`, because the free memory sat in other heaps.

> [!WARNING]
> **Common mistake: "my cleanup runs last"**
>
> Other libraries clean up when a thread ends, too, and the order isn't fixed. If one of them calls `malloc` after ours has run, the thread gets a heap *again*, and must return it again. `test_late_allocation` does that on purpose.

> [!NOTE]
> **What could be different**
>
> - **A cache per thread in front of shared arenas**, as in glibc and jemalloc. A thread keeps a few blocks of each size and gets more in batches, under a lock.
> - **One heap per processor**, as in newer versions of TCMalloc. There are far fewer processors than threads. But a thread can be moved to another processor between any two instructions, and it takes help from the kernel to notice (*restartable sequences*).
> - **Adopting single pages** when a thread ends, as in mimalloc. That's better if a few long-lived threads remain. Our whole heaps are simpler, and `page->heap` never changes.

## Exercises

1. `count_used` loads and stores `used` in two steps, although it's atomic. Why isn't that a race?
2. Swap the two lines in `heap_collect`, as in the box above, and run `make test-real`. Give it a minute.
3. Suppose that B frees 100 blocks of A, and A never allocates again. When does this memory go back to Linux?

<details>
<summary><b>Solutions</b></summary>

1. Only the owner ever writes it, so nobody can get in between. It's atomic because the statistics *read* it from another thread at the end of the program.
2. `producer_consumer` should fail, because memory grows, or hang. Press Ctrl+C in that case.
3. When A ends, or never, if it lives as long as the program. That's a real weakness of designs like ours. mimalloc's documentation recommends calling its collect function now and then in such threads.

</details>

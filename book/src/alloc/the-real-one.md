# The Real One: mimalloc

> **You'll learn:** to find your way in a large allocator, what it does that ours doesn't, how to make a first contribution, and how to answer questions about all this.

[mimalloc](https://github.com/microsoft/mimalloc) comes from Microsoft Research and is used by many large programs. We followed its ideas, so you'll recognise a lot. All links go to version **3.7.3** from December 2026, commit `b6d7aea`. Newer versions will look different.

It has about 37,000 lines, and ours has about 650. Don't try to read it from start to end. Nobody does. Take *one path* that you know, and follow it.

## Following `malloc`

Open [`mi_page_malloc_zero` in `src/alloc/alloc.c`](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/alloc.c#L78). It's long, but most of it is inside `#if` for debugging and statistics. What's left is our `alloc_small`: take the first block of `page->free`, move the list on, and count.

> [!IMPORTANT]
> **Pause and predict**
>
> Where does it check whether this thread has a heap already?

Nowhere, and you know why. There's [an empty heap called `_mi_theap_empty`](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/heap/process.c#L150) that each thread starts with. It's our `no_heap`.

Now the pages. [`mi_page_kind_t`](https://github.com/microsoft/mimalloc/blob/v3.7.3/include/mimalloc/types.h#L284) says "small blocks go into 64KiB pages" and "medium blocks go into 512KiB pages". And [`mi_bin`](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/page-queue.c#L49) is our `size_class`, with four steps for each doubling instead of eight.

## Following `free`

[`mi_free_nonnull`](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/free.c#L468) asks the same question as ours: is this page mine? But look at how. It compares thread ids with an *exclusive or*, and has hidden some flags in the lowest bits, such as "this page is full". One comparison answers several questions.

If the page belongs to another thread, [`mi_free_block_mt_publish_n`](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/free.c#L147) pushes the block with compare and exchange. It's the first loop of our `free_remote`, almost word for word.

And our trick for dividing? It's there as [`block_recip`](https://github.com/microsoft/mimalloc/blob/v3.7.3/include/mimalloc/types.h#L267). But it's only compiled in for the *secure* versions. The normal one doesn't check for pointers into the middle of a block at all. That's probably one reason why it's faster than ours: it trusts the program more.

## What theirs does that ours doesn't

| | mimalloc 3.7.3 | Ours |
|---|---|---|
| A thread ends | gives up single pages; whoever [frees into one](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/free.c#L756) can take it over | the whole heap waits for a new thread |
| Telling the owner about a freed block | not needed: the owner looks into its pages now and then | the `pending` list |
| Many frees into other pages | [collected and sent in batches](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/free.c#L988) | one at a time |
| An empty page | [stays for a while](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/alloc/page.c#L758), and its memory goes back later | goes back at once, except the last |
| `fork` | tries to [save the pages of the lost threads](https://github.com/microsoft/mimalloc/blob/v3.7.3/src/heap/subproc.c#L456) | gives them up |
| Attacks | can encode its lists, so that overwritten ones are noticed | nothing |
| Systems | Windows, macOS, Linux, BSD, WebAssembly and more | Linux on x86-64 |

The last two rows are where most of the 37,000 lines are. A real allocator isn't mainly a cleverer algorithm. It's the same algorithm, plus a hundred places in the world where something is different.

## Build it and run its tests

You can't contribute to something that you can't build. This takes a few minutes:

```bash
sudo dnf install cmake gcc-c++
git clone --branch v3.7.3 https://github.com/microsoft/mimalloc ~/cloud-build/mimalloc
cd ~/cloud-build/mimalloc
cmake -S . -B out -DCMAKE_BUILD_TYPE=Release
cmake --build out -j8
ctest --test-dir out
```

All 18 tests passed for me, in 20 seconds. After this, our `bench/run.py` can use it too, if you also have jemalloc.

> [!TIP]
> **Try it**
>
> Break it! In `src/alloc/free.c`, find a line that you understand, make it wrong, build it, and run the tests. Which one notices? You know this game already, and it's the fastest way to learn what a strange codebase takes for granted.

## Your first contribution

I looked at what others have contributed in December 2026. These were all accepted:

| Change | Lines |
|---|---|
| [Compare the cmake directory name as a string](https://github.com/microsoft/mimalloc/pull/1561) | 1 |
| [Fix the version in an example](https://github.com/microsoft/mimalloc/pull/1554) | 3 |
| [Fix warnings](https://github.com/microsoft/mimalloc/pull/1535) | 1 |
| [Fix a use after free at the end of a thread](https://github.com/microsoft/mimalloc/pull/1523) | 28 |

The first one was from somebody who had never contributed there before. And the last one is *exactly* our chapter about threads. Read it. You'll understand it.

How to find your own:

1. **Use it for something.** Build it, follow the readme word for word, and run the tests on your machine. Anything that's wrong, unclear or gives a warning is a candidate. That's how the first three came about.
2. **Look at the [open issues](https://github.com/microsoft/mimalloc/issues).** There's a label called "good first issue", but no open issue had it when I looked. Take one where somebody reports a problem, and *reproduce* it. A comment with a small program that shows the problem helps the maintainers, even if you never fix it.
3. **Ask before you build something large.** Write into the issue what you'd like to do. For one line, just send it.
4. **Start from the right branch.** These changes went to `dev3`, not to the default branch.
5. **Microsoft asks for a signature.** A bot will point you to a *Contributor License Agreement* on your first pull request. It says that you may give them this code, and that they may use it. Read it before you agree.

> [!WARNING]
> **Common mistake: sending code that you can't explain**
>
> A maintainer will ask "why here?" and "what if two threads do this?". If the answer is "an AI wrote it", you've wasted their time and your good name. Use any tool to *understand*. But only send what you could defend without it.

## Questions that you may hear in an interview

Say your answer out loud before you open it. That's the only honest test.

<details>
<summary><b>1. What happens when a program calls <code>malloc(100)</code>?</b></summary>

The size is rounded up to a class. The thread looks into its own page for this class and takes the first free block. There's no lock and no trip to the kernel. If the page is empty, it collects blocks that other threads have freed, then takes a new page, and only if there's none does it ask Linux with `mmap`. Real memory only appears when the program touches it.

</details>

<details>
<summary><b>2. How does <code>free</code> know the size?</b></summary>

Either from a header in front of the block (glibc), or from the page that it lies in. With aligned segments, you find the page's data by clearing the low bits of the address.

</details>

<details>
<summary><b>3. What is fragmentation? Which kinds are there?</b></summary>

*Internal*: a block is larger than what was asked for, because of rounding. *External*: there's enough free memory, but in pieces that nobody can use. Size classes accept a little of the first to avoid much of the second.

</details>

<details>
<summary><b>4. Why is an allocator with one lock slow, even if the lock is held only briefly?</b></summary>

Waiting threads are put to sleep and woken up again by the kernel, which costs more than the work itself. And the cache lines with the lock and the list travel between the processors. In our test, 16 threads together were over 70 times slower than one.

</details>

<details>
<summary><b>5. Thread A allocates, thread B frees. What are the options?</b></summary>

B keeps the block: fast, but memory can grow without limit if A only allocates. B locks A's heap: correct, but they get in each other's way. B pushes it onto an atomic list that A empties later: no lock, and A pays only when it needs blocks.

</details>

<details>
<summary><b>6. What is the ABA problem, and why doesn't it matter for your list?</b></summary>

A thread reads the first node and its successor. Meanwhile others take the node away and later put it back. The compare and exchange succeeds, but the successor is out of date. It needs somebody who takes away *single* nodes. Our owner always takes the whole list.

</details>

<details>
<summary><b>7. A server's memory doesn't go down after a peak. Is it a leak?</b></summary>

Not necessarily. The allocator may keep free memory for later, or a few living blocks hold on to whole segments. I'd compare what's in use inside the allocator with the resident memory, and look at whether it keeps growing with *each* peak. Then I'd try another allocator.

</details>

<details>
<summary><b>8. What can go wrong with <code>fork</code> in a program with threads?</b></summary>

Only the calling thread exists in the child. A lock that another one held stays locked forever, and data that it was changing may be half finished. So allocators take their locks before the fork and release them on both sides. Between `fork` and `exec`, a child should do as little as possible.

</details>

<details>
<summary><b>9. What do acquire and release mean?</b></summary>

If a thread reads with *acquire* what another wrote with *release*, it also sees everything that the other did before that. In our list, the freeing thread writes `next` and then releases the block. The owner acquires the list and can trust each `next`.

</details>

<details>
<summary><b>10. How would you test an allocator?</b></summary>

Fill each block with its own pattern and check it. Random calls with a printed seed. Threads that free each other's blocks, under ThreadSanitizer. Watch the memory, because most mistakes don't crash. Run real programs with `LD_PRELOAD`. And plant mistakes, to see whether the tests notice.

</details>

## What you've built

Remember the four questions of a systems engineer?

1. **Who owns this?** Each page belongs to one heap, and each heap to one thread. Only two lists are shared.
2. **What does it cost?** Usually no lock and no trip to the kernel. We've counted the rest.
3. **What if it stops right here?** Reading `pending_next` first. Taking the lock before `fork`.
4. **How would I know?** Patterns, planted mistakes, and a line of statistics.

It runs Python, Git and SQLite. In the finale of this book, it will carry a database.

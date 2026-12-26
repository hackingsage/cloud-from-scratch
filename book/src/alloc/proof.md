# Proving It

> **Source:** `alloc/tests/`, `alloc/bench/`, `book/data/alloc-bench.txt` · **You'll learn:** how to test code whose mistakes are invisible, how to test the *tests*, and how a benchmark lied to me.

A broken allocator doesn't print "I'm broken". It gives two parts of a program the same bytes, and an hour later something completely different falls over. How can you trust one?

## Make mistakes visible

Every block that the tests get is filled with its own pattern and checked before it's freed. This is the core of the hardest test. Sixteen threads pack parcels, put them on a shelf, take whatever lies there, and open it:

```c
{{#include ../../../alloc/tests/threads.c:pass_around}}
```

That's 20 million blocks, and nearly every one is freed by a thread that didn't allocate it.

The random test with one thread works the same way, and it prints its **seed**. If it fails for seed 17, it fails for seed 17 every time. Without that, a random test only tells you that you had bad luck.

And ThreadSanitizer watches the thread tests once more. It notes for every access to memory which thread it was, and whether something ordered it before the last one. So it finds a race even if nothing went wrong this time.

> [!NOTE]
> **When the tool falls over**
>
> ThreadSanitizer crashed in our test for late cleanups. My code, or the tool? The stack trace ended inside of the tool, called from the very first instruction of our function. It stops watching a thread when that thread ends, and can't cope with code that runs even later. So this test does fewer rounds under it. Blaming the tool is allowed, but only *with evidence*.

## Who tests the tests?

> [!IMPORTANT]
> **Pause and predict**
>
> All tests are green. That can mean two things. Which ones, and how can you tell them apart?

Either the code is right, or the tests look in the wrong place. To find out, **break the code on purpose**. `make plant` does it eleven times, each time in a fresh copy. Before that, it runs the tests *without* a mistake. If they fail even then, catching one means nothing.

| The mistake | Who noticed |
|---|---|
| a size gets a class that's too small | `classes`: "4097 gets class 47 of 4096" |
| `calloc` doesn't clear blocks between 8 and 64 KiB | `calloc` |
| `calloc` trusts a large block that was used before | `calloc` |
| a full page never comes back into the list | `out_of_memory` |
| `malloc` gives up although other heaps have free memory | `usable_again` |
| `free` changes `errno` | `errno` |
| no cleanup when a thread ends | `short_threads`: memory grows to 4 GB |
| `remote` is written without compare and exchange | `producer_consumer`: memory grows |
| `pending_next` is read too late | `producer_consumer`: memory grows, or it hangs |
| our fork handlers aren't the first in line | `forks`: it hangs |
| no handler for `fork` | `fork_busy`: a child waits forever |

I ran it several times, and the last one **slipped through once in four runs**. A test that finds a mistake "usually" is a trap. One day it's green, and you believe it. After making the test nastier, it caught the mistake in eight of eight.

Notice also what *isn't* in the table: none of these were caught by "it crashed". Several showed up only as memory that grows. If the tests hadn't looked at that, they'd have been green.

## How fast is it?

Millions of pairs of `malloc` and `free` per second, all threads together. More is better:

| | Threads | glibc | jemalloc | mimalloc | **ours** |
|---|---|---|---|---|---|
| **small** | 1 | 107 | 142 | **194** | 126 |
| 16 to 128 bytes | 4 | 394 | **525** | 507 | 463 |
| | 16 | 588 | 674 | **806** | 630 |
| **mixed** | 1 | 15 | 24 | **48** | 44 |
| up to 32 KiB, 10,000 alive per thread | 4 | 57 | 88 | 153 | **156** |
| | 16 | 56 | 115 | 161 | **176** |
| **large** | 1 | 0.12 | 0.94 | **1.13** | 0.25 |
| 64 KiB to 1 MB, 20 alive per thread | 4 | 0.57 | 2.12 | **2.31** | 0.61 |
| | 16 | 0.53 | 2.69 | **2.79** | 0.50 |
| **remote** | 1 | 45 | 64 | **200** | 103 |
| the next thread frees (with one thread, itself) | 4 | 48 | **121** | 82 | 63 |
| | 16 | 33 | **75** | 60 | 54 |

And the most memory with 16 threads in `mixed`: glibc 507 MiB, ours 668, mimalloc 698, jemalloc 755.

**Where ours loses:**

- With **large** blocks, jemalloc and mimalloc are about four times as fast, and over five times with 16 threads. We keep only a few of them, and each one that we don't keep means new pages from Linux.
- With **small** ones and a single thread, mimalloc is half as fast again.
- When **others free**, jemalloc is nearly twice as fast with 4 threads. It collects such blocks and returns them in batches. We go to the owner's page with each single one, and two processors fight over it.

There's one more surprise in the raw data. `simple`, our bad allocator, *wins* with large blocks and a single thread, with 1.85 million. It never gives anything back, so it never needs new pages. Being fast is easy if you ignore the price.

**And in a real program?** SQLite inserting and sorting half a million rows:

| glibc | jemalloc | mimalloc | simple | ours |
|---|---|---|---|---|
| 0.388 s | 0.388 s | 0.378 s | 0.381 s | 0.386 s |

> [!IMPORTANT]
> **Pause and predict**
>
> `simple` is 30 times slower than ours with small blocks and one thread. Why does SQLite hardly notice?

Because SQLite hardly calls `malloc`. It manages its memory itself, in pages of its own. All five are within the noise of each other: ours took 0.376 to 0.397 seconds, and glibc 0.365 to 0.408. If your program doesn't spend its time in the allocator, a better allocator won't help you. *Measure that first.*

## The number that was too good

My first table looked different. mimalloc was as fast as glibc in every single row. It even used the same memory, to the megabyte.

Two programs that different can't behave so much alike. I looked inside the library that Fedora ships as mimalloc, and it doesn't *have* a function called `malloc`, only `mi_malloc`. `LD_PRELOAD` loaded it, nobody called it, and glibc did all the work. I had measured glibc twice, and nearly wrote that mimalloc isn't any better.

Now I build mimalloc from its source, and the benchmark asks where `malloc` really comes from:

```python
{{#include ../../../alloc/bench/run.py:source}}
```

> [!WARNING]
> **Common mistake: measuring something else**
>
> A benchmark always gives you a number. It never tells you *of what*. So prove that the thing you want to measure is really running, and be most suspicious of results that you like, or that look too regular.

## What somebody else sees

When everything above was done, all tests were green, and the seven mistakes that we had planted by then were caught. Then a reviewer who hadn't seen any of it before took a look, and found six real problems within minutes. `fork` could hang. `malloc` gave up too early. Large blocks were 600 times slower than glibc, and the benchmark simply stopped before that size.

None of our tests could have found them, because we had written the tests with the same blind spots as the code. Four of the planted mistakes in the table are from that review. So test your tests, *and* show your work to somebody.

## The small print

- Medians of five rounds of two seconds, in a Fedora VM with 8 virtual processors on a Core Ultra 9 185H. In each round, the order was shuffled.
- With 16 threads on 8 processors, half of them are waiting at any time.
- The laptop has fast and slow cores, and the VM doesn't know which it gets. Single rounds can be off by a lot: jemalloc once managed 80 million in `small` with one thread, instead of 142. That's why the table has medians, and the file has everything.
- The blocks are replaced at random. Real programs have patterns, and allocators use them.

> [!TIP]
> **Try it**
>
> Without jemalloc or mimalloc, you can still compare ours with glibc:
>
> ```bash
> B=~/cloud-build/alloc
> for mode in small mixed large remote; do
>     $B/bench $mode 4 2
>     LD_PRELOAD=$B/liballoc.so $B/bench $mode 4 2
> done
> ```

## Exercises

1. Think of an eighth mistake, plant it in `alloc.c`, and run `make test-real`. If the tests stay green, you've found a gap. That's worth more than another passing test.
2. Our allocator notices when a program frees the same block twice *in a row*. Write a double free that it doesn't notice. What happens afterwards?
3. Which single number from the first table would you put in an advertisement for our allocator? And which one for jemalloc?

<details>
<summary><b>Solutions</b></summary>

1. For example, let `alloc_slow` hand out one block more than fits (`carved <= capacity`). `out_of_memory` crashes, because the last block of the last page reaches beyond the segment.
2. `free(a); free(b); free(a);` with blocks of the same size. `a` is then twice in the list, and two later calls of `malloc` return the same address. Nothing complains, until two parts of the program write to it. Noticing it would take a mark in each block, or a bit for each block in the page.
3. "Three times as fast as glibc!" (mixed, 16 threads), and "over five times as fast as ours!" (large, 16 threads). Both are true. Now you know how advertisements are made.

</details>

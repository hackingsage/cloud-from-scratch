# Watching It Go Wrong

> **Source:** `alloc/bench/holes.c`, `alloc/bench/bench.c`, `book/data/alloc-bench.txt` · **You'll learn:** fragmentation, what a single lock really costs, and how to measure both.

`simple.c` passes every test. Now let's see why nobody uses such an allocator for a server.

## Holes

```c
{{#include ../../../alloc/bench/holes.c:holes}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> We allocate 50,000 blocks of 1,000 bytes, with a tiny one after each. We free all the large ones, so nearly 50 MB are free. Then we want 50,000 blocks of 1,100 bytes. How much memory does the program have at the end?

```text
start                                           1 MiB   0.00 s
50,000 blocks of 1000 bytes, small ones between   52 MiB   0.02 s
the large ones are free again                  52 MiB   0.06 s
50,000 blocks of 1100 bytes                   105 MiB   0.11 s
```

**Twice as much.** The free memory is there, but in holes of 1,016 bytes, and none of them is large enough for 1,100. Between each two holes sits a tiny block that's still in use, so they can't be joined. That's called **fragmentation**. A server that runs for weeks can collect a lot of it, with sizes that shift a little over time.

And look at the time. Just freeing took 0.04 seconds, twice as long as allocating. Each `free` walks through the sorted list to find its place.

Is it only our simple one? The same program with others:

| At the end | Resident |
|---|---|
| simple | 105 MiB |
| glibc | 105 MiB |
| jemalloc | 116 MiB |
| mimalloc | 66 MiB |
| the one that we build next | **58 MiB** |

I didn't expect that, and you shouldn't read too much into it. The program was *made* to hurt an allocator like ours. For each allocator, you could write one that makes it look bad. (jemalloc returns free memory only after a while, and this program is over too soon.)

## One lock

The second problem needs several threads. In this test, called `small`, each thread has 1,000 blocks of 16 to 128 bytes, and keeps replacing a random one. The threads have *nothing* to do with each other.

> [!IMPORTANT]
> **Pause and predict**
>
> One thread manages 3.9 million pairs of `malloc` and `free` per second. The machine has 8 processors. How many do 4 threads manage together? And 16?

| Threads | simple, million pairs per second | glibc |
|---|---|---|
| 1 | 3.9 | 107 |
| 4 | 0.29 | 394 |
| 16 | 0.06 | 588 |

It doesn't get faster, and it doesn't stay the same. With 16 threads, it's **over 60 times slower than with one**.

You'd expect that threads wait for each other, and that only one can work at a time. But that would give 3.9 in each row. The rest comes from two things:

- **Going to sleep and waking up.** A thread that finds the lock taken asks Linux to be put to sleep. Whoever opens the lock must have it woken up. Both are trips to the kernel, and they cost far more than the work that the lock protects.
- **Memory on the move.** Each processor has its own fast cache. The list and the lock are written by everybody, so they always have to be fetched from the processor that wrote them last.

And there's more to search, because the list now has the holes of all threads.

> [!WARNING]
> **Common mistake: "more threads, more speed"**
>
> What counts is what the threads *share*. If they all have to go through one door, more threads only make the crowd in front of it larger. If you ever see a program that gets slower with more processors, look for the door.

(Medians of five rounds of two seconds, in a Fedora VM with 8 virtual processors on a Core Ultra 9 185H. The raw numbers are in `book/data/alloc-bench.txt`. We'll look at all allocators, and at the small print, in [Proving It](proof.md).)

> [!TIP]
> **Try it**
>
> In the folder `alloc`, after `make`:
>
> ```bash
> B=~/cloud-build/alloc
> LD_PRELOAD=$B/libsimple.so $B/holes
> LD_PRELOAD=$B/libsimple.so $B/bench small 1 2
> LD_PRELOAD=$B/libsimple.so $B/bench small 16 2
> ```
>
> `bench` prints the pairs per second, the most memory in KiB, and the file that `malloc` came from. Start it without `LD_PRELOAD` too.

## What we need

1. Blocks of different sizes must not get in each other's way.
2. Finding a block must not take longer when there are more of them.
3. Threads must not share anything, as long as they needn't.

The next chapter does the first two, and the one after it the third.

## Exercises

1. Change `holes.c` so that the second size is 900 instead of 1,100. Predict the result for `libsimple.so`, then try it.
2. Would a *spinlock* help, where a waiting thread keeps trying instead of going to sleep? Think of 16 threads on 8 processors.

<details>
<summary><b>Solutions</b></summary>

1. The memory hardly grows, to 53 MiB, because every block fits into a hole. But did you predict the *time*? When I tried it, the last step took **4.5 seconds** instead of 0.05. Each hole leaves a rest of about 100 bytes at the front of the list, and every search for 900 walks past all of them. If you double the number of blocks, it takes about four times as long.
2. With few threads, perhaps. With 16 threads on 8 processors, the one that holds the lock may not be running at all, and all the others burn their time waiting for it. The real answer is still the same: don't share.

</details>

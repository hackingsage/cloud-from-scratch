# Where Memory Comes From

> **Source:** `book/code/mmap.c` · **You'll learn:** what an address is, how a program gets memory from Linux, why most of it doesn't exist, and what a trip to the kernel costs.

Before we write an allocator, we need something to hand out. Where does a program get memory from?

## Every program lives in its own world

Two programs can both have something at address `0x7f0000001000`, and it's not the same thing. Addresses in a program are **virtual**. For each one, the processor looks up where it really is, in a table that Linux keeps for each process.

This table doesn't work with single bytes, but with **pages** of 4,096 bytes. A page is the smallest thing that Linux can give you.

## Asking

The question is called `mmap`:

```c
{{#include ../../code/mmap.c:ask}}
```

It reads: "anywhere you like (`NULL`), this many bytes, for reading and writing, just for me (`PRIVATE`), and not from a file (`ANONYMOUS`)".

> [!IMPORTANT]
> **Pause and predict**
>
> We ask for 1 GiB. Then we write to the first 100 MiB of it. How much memory does the program have after each step?

```text
after mmap of 1024 MiB: 1 MiB
after using 100 MiB:    101 MiB
after munmap:           1 MiB
```

After `mmap`, *nothing* has changed. Linux has only written down that these addresses are ours now. When we touch a page for the first time, the processor finds no entry in the table, and stops. Linux steps in, finds a free page of real memory, fills it with zeros, and lets us go on. We don't notice. That's a **page fault**.

So there are two kinds of memory use, and you must never confuse them:

| | What it means | Where you see it |
|---|---|---|
| **Mapped** | addresses that we may use | `VmSize` in `/proc/self/status` |
| **Resident** | memory that's really there | `VmRSS`, and the peak in `VmHWM` |

Addresses cost almost nothing. A program has 128 TiB of them. Our allocator will waste addresses shamelessly, and be stingy with memory.

> [!NOTE]
> **Always zeros**
>
> A fresh page is full of zeros, and not out of kindness. It may have belonged to another program a moment ago, with passwords in it. Our `calloc` uses that: a large block comes straight from Linux, so it needn't be cleared again.

## Why not simply use `mmap` for everything?

```c
{{#include ../../code/mmap.c:cost}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> How many times slower is `mmap` than `malloc`? Ten times? A hundred?

```text
mmap, touch, munmap:    4635 ns
malloc, touch, free:    5 ns
```

Nearly **a thousand times** (three runs: 4,581 to 4,742 ns, against 5 to 9 ns, in a Fedora VM on a Core Ultra 9 185H). Twice we go into the kernel, once there's a page fault, and in between the table must change. And each block would take at least 4,096 bytes, even for a single number.

There's the whole job of an allocator in one sentence:

> **Go to the kernel rarely, for a lot at once, and cut it up yourself.**

> [!WARNING]
> **Common mistake: "`malloc` succeeded, so I have the memory"**
>
> `malloc` got *addresses*. Linux promises more of them than it has memory, because most programs never use everything they ask for (*overcommit*). If everybody does want theirs, Linux ends a program, and not always the guilty one. So with large sizes, `NULL` is not the only way to fail.

> [!TIP]
> **Try it**
>
> In the folder `book/code`:
>
> ```bash
> gcc -std=gnu11 -O2 -o /tmp/mmap mmap.c && /tmp/mmap
> ```
>
> Then look at what your shell has mapped: `cat /proc/$$/maps`. Each line is one region, with its addresses, its rights, and the file it came from.

## Exercises

1. Change the `memset` so that it *reads* the first 100 MiB instead of writing them, for instance by adding all bytes up. What does the resident memory say now? Can you explain it?
2. Touch only one byte in every 4,096 of the first 100 MiB. How much memory do you get?

<details>
<summary><b>Solutions</b></summary>

1. It stays at about 1 MiB. Linux knows that all of these pages are zeros, so it shows you the same one page of zeros everywhere, and you can only read it. You get your own page when you write. (Print the sum, or the compiler will remove your loop.)
2. The full 100 MiB. A page is all or nothing.

</details>

# Living Inside Real Programs

> **Source:** `alloc/alloc.c`, `alloc/stats.c`, `alloc/tests/real.sh`, `alloc/tests/old-libc.sh` · **You'll learn:** how to replace `malloc` in a finished program, what must never happen inside an allocator, `fork`, and a test that broke what it tested.

Our tests know our allocator. Python doesn't. It was compiled long ago and simply calls `malloc`. How does it get ours?

## Who answers when somebody calls `malloc`?

When you start a program, the **dynamic loader** runs first. It loads the libraries, and for each name such as `malloc` it looks for the first library that has it. `LD_PRELOAD` puts a library at the front of the line:

```mermaid
flowchart LR
    P["python calls malloc"] --> L{"who has it first?"}
    L -->|with LD_PRELOAD| A["liballoc.so"]
    L -->|otherwise| C["libc.so"]
```

Nothing is patched. It's an official feature, and tools like Valgrind and ASan depend on similar ones.

> [!WARNING]
> **Common mistake: replacing only `malloc` and `free`**
>
> If we forgot `memalign`, a program would get such a block from glibc, and give it back to *our* `free`. So it's all or nothing: `malloc`, `calloc`, `realloc`, `free`, `reallocarray`, `aligned_alloc`, `posix_memalign`, `memalign`, the ancient `valloc` and `pvalloc`, and `malloc_usable_size`. (I had forgotten the two ancient ones myself, and a reviewer found it.) Our `simple.c` can't align to more than 16, and so it says no to those, rather than let glibc answer.

## Things you can't do in here

Inside `malloc`, there's no `malloc`. That sounds obvious, but many functions allocate in secret:

- **`printf`** may allocate a buffer. So `die` and the statistics use `write`, and format numbers by hand.
- **`pthread_setspecific`** may allocate. In `heap_get` the thread's heap is set one line *before* it. If it calls us again, everything is ready.
- **`errno`** belongs to the program. If `free` calls `munmap`, that could change it. Then a program that frees something between an error and its message would print nonsense. So `segment_free` puts it back. My first test for this was worthless: a `munmap` that *succeeds* doesn't touch `errno`, so the test passed even without our code. Now the test makes `munmap` fail.

There's also a trap in the compiler. GCC knows what `malloc` followed by `memset(p, 0, n)` means, and replaces the two with `calloc`. Inside our own `calloc`, that would be a function that calls itself forever. The flag `-fno-builtin` switches that off.

## The child with a locked door

`fork` copies a process. But of all its threads, it copies **only the one that called it**.

> [!IMPORTANT]
> **Pause and predict**
>
> Thread B is just putting a heap into the waiting line, and holds the lock. In this moment, thread A calls `fork`. What does the child see when it starts a thread?

A locked lock. And B, who would unlock it, doesn't exist in the child. It waits forever. This is one of the oldest traps in Unix. It happens once in a thousand starts, and of course never on your own computer.

The solution is that A takes the lock itself before the copy is made. Then it's certain that nobody else has it:

```c
{{#include ../../../alloc/alloc.c:fork}}
```

Our first test for this *missed* the mistake in one of four runs. The lock was simply held too rarely. Now six threads do nothing but start and end others while we fork 2,000 times.

### And then there are the others

I thought that was it. Then a reviewer wrote a small library that has a lock and fork handlers *of its own*, as many real ones do, and the program hung every time.

`fork` calls the handlers for "before" in reverse order, and those for the child in the normal order. Ours were registered *after* the other library's. So in the child, the other library's handler ran first, called `malloc`, and met our lock, which was still closed.

An allocator must be the **first** to register. Then its lock is the last to close and the first to open, and everybody else can allocate in their handlers. But preloaded libraries start *last*. There's an old switch in the linker for exactly this kind of library, `-z initfirst`, and with it the hang was gone.

It had a price that I hadn't expected. We now start even before the C library knows the environment variables, and `ALLOC_STATS` stopped working. So the statistics ask for it at the end of the program.

> [!WARNING]
> **Common mistake: a test that the compiler removes**
>
> When I rebuilt the reviewer's library as a test, it passed at once. Suspicious! GCC had seen `malloc`, `memset` and `free` of memory that nobody reads, and removed all three. The library didn't allocate at all. See every test fail once before you believe it.

## One line at the end

With `ALLOC_STATS=1`, the program says goodbye like this:

```text
alloc: peak 17040 KiB mapped, 4 KiB in blocks at exit, 17035 KiB held but not in blocks, 0 KiB returned
```

> [!IMPORTANT]
> **Pause and predict**
>
> This was Python adding up some numbers. We held 17 MiB, and only 4 KiB of it were in use at the end. Is that bad?

It looks worse than it is. "Mapped" counts *addresses*, and a segment has 4 MiB of those from the first byte on. Most of it was never touched, so no memory was ever there. `VmRSS` tells you what's really used. If you compare allocators, always compare that one.

## The test that broke the test

`make real` lets our allocator work inside programs that we didn't write:

- **Python** runs 823 of its own tests, for JSON, dictionaries, lists, regular expressions and threads. `PYTHONMALLOC=malloc` switches off Python's own allocator for small objects, or ours would have little to do.
- **Git** clones this repository, checks it and packs it.
- **SQLite** inserts 500,000 rows, builds an index, sorts, and checks the file.

The first time, 45 of Python's tests failed. I expected a terrible bug. But with the statistics switched off, all of them passed.

What had happened? Python's tests start *more* Pythons, and check that those print nothing unexpected. Ours printed its line. The measurement had changed what was measured. Now the line is checked with a separate, tiny program, and the test suite runs without it.

## An older world

A program in a container brings its own C library, and that one is often older. If our library asks for a function from a newer version, **the program doesn't start at all**: `version 'GLIBC_2.38' not found`. One preloaded library that's too new takes everything down with it.

(If the library's *file* is missing, it's the other way round. The loader prints a warning, and the program runs without us. That's no better, because you may not notice.)

So a test looks at what we ask for, and then runs Perl in a real Debian 12:

```bash
{{#include ../../../alloc/tests/old-libc.sh}}
```

> [!NOTE]
> **What could be different**
>
> - **Linking it in** when you build your own program is simpler and faster than preloading. Many large programs do that with jemalloc or mimalloc.
> - **Programs that don't ask.** Go never calls `malloc`. It has its own allocator, as tightly tied to its garbage collector as ours is to threads. `LD_PRELOAD` does nothing there, and nothing for programs that are linked statically.

> [!TIP]
> **Try it**
>
> Which of your programs can live with our allocator?
>
> ```bash
> ALLOC_STATS=1 LD_PRELOAD=~/cloud-build/alloc/liballoc.so git log --oneline | tail -3
> ALLOC_STATS=1 LD_PRELOAD=~/cloud-build/alloc/liballoc.so perl -e 'print "x" x 10, "\n"'
> ```

## Exercises

1. Run `ls` with `LD_PRELOAD` and `ALLOC_STATS=1`, as in the box above. There's no line! Is our allocator in use? Find out with `strace`.
2. The child of a `fork` loses what's in the heaps of the other threads. Why can't it simply put these heaps into the waiting line?
3. What would happen if `die` called `printf` instead of `write`? Think of a program that frees something twice.

<details>
<summary><b>Solutions</b></summary>

1. It is. `ls` closes its standard error itself before it ends, to notice if the disk is full. Our line comes later, and `strace` shows the failed attempt: `write(2, "alloc: peak ...") = -1 EBADF`. A missing message isn't proof that nothing happened.
2. Another thread may have been in the middle of changing its heap when the copy was made. A list could be half linked. Nobody can tell from outside, so the only safe way is not to touch it. (mimalloc does try to save such pages.)
3. Often nothing. But `printf` may want a buffer from `malloc`, and we've just found out that our lists are damaged. In the worst case it calls `malloc`, that fails, calls `die`, and so on.

</details>

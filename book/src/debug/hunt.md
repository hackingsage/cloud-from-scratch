# Threads, Watchpoints and a Memory Bug

> **Source:** `debug/src/process.rs`, `debug/src/debugger.rs`, `debug/tests/programs/overflow.c`, `after_free.c` · **You'll learn:** how to stop sixteen threads at once, a race that only one run in thirty shows, what children do with our breakpoints, and how the processor finds a memory bug for you.

This is the chapter that the others were for. First we need two more tools.

## Stopping everybody

If one thread stops, the others must stop too. Otherwise the values that you're looking at change while you read them. So we ask each running thread to stop, and wait until all of them have:

```rust
{{#include ../../../debug/src/process.rs:stop_all}}
```

Meanwhile, others may run into a breakpoint of their own. Their events go into the line, and `continue` shows them one after the other, before anything runs again.

> [!IMPORTANT]
> **Pause and predict**
>
> Sixteen threads run over the same breakpoint, 100 times each. How many stops should you get? And which mistakes would give you fewer, or more?

Exactly 1,600. You get fewer if a thread runs past while the `cc` is missing, or if an event is thrown away. You get more if a thread that was already reported runs into the same `cc` again. The test counts them, for each thread.

## One run in thirty

All tests were green. I ran them again, sixty times. In a few of those runs, this came out:

```text
thread 3 got SIGTRAP: tick (who=1) at crowd.c:13
```

A signal that nobody had sent. What had happened?

1. Thread 3 runs into our `cc`. Linux makes a note: it must get a `SIGTRAP`.
2. *Before* Linux delivers it, we ask all threads to stop. Linux reports **that** first.
3. Thread 3 stands still, and we believe that it's somewhere harmless. The note is still waiting.
4. The user deletes the breakpoint, and continues.
5. Now the signal arrives. There's no breakpoint at this address any more. So it must be the program's own signal!

And if the user had typed `detach` instead, nobody would have been there to catch the signal. It would have **killed the program**.

The cure is to look for such notes when we stop a thread. Linux lets you peek at the signals that are waiting:

```rust
{{#include ../../../debug/src/process.rs:trap_waiting}}
```

If there's one, we let the thread go on once more. It can't run a single instruction, because the signal comes first. And now we hear about it while we still know what it means.

> [!NOTE]
> **You're in good company**
>
> Delve, the debugger for Go, has the same problem and calls it a *phantom breakpoint*. You'll see its solution in the [next chapter](the-real-one.md).

> [!WARNING]
> **Common mistake: "it failed once, but now it's green again"**
>
> That's not a flaky test. It's a bug with good camouflage. Run it a hundred times, write down everything when it fails, and don't rest until you can say *why*, step by step, as in the list above.

## Children

`fork` copies the memory, and with it our `cc` bytes. We don't hold the child, so its first breakpoint would kill it. So we catch the moment of the `fork`, clean the child's memory, and let it go.

> [!IMPORTANT]
> **Pause and predict**
>
> `system("ls")` uses a faster variant, `vfork`. There, nothing is copied. The child runs *in the parent's memory* until it starts another program, and the parent waits. We clean the child's memory as before. What have we done?

We've deleted the *parent's* breakpoints. They're the same bytes. So for this short time, we take them out for both, keep all other threads still, and put them back when Linux tells us that the child is done:

```rust
{{#include ../../../debug/src/process.rs:vfork}}
```

And with `exec`, the process becomes a different program. All our addresses mean something else now. We forget them, and look up the user's breakpoints by their *names* again.

## The processor watches for you

Now to the best tool in this part. You often know *what* is wrong: this pointer has a value that nobody ever gave it. But who did it? It could be any line in the program.

You could check the variable after every instruction. At 16 microseconds each, that takes forever. But the processor has four **debug registers**. You put an address into one, and it compares *every single write* of the program with it, in hardware, and at full speed.

```rust
{{#include ../../../debug/src/process.rs:debug_registers}}
```

There are only four, and each can watch 1, 2, 4 or 8 bytes. They belong to a thread, so each one must get them, also those that are born later. If you forget that, `watch` works in all tests with one thread.

A local variable is special. When its function returns, the next call uses the same memory for something else, and the watchpoint would report nonsense. So a hidden breakpoint waits at the return address, and then we drop it and say so:

```rust
{{#include ../../../debug/src/debugger.rs:add_watch}}
```

## Hunt number one: the overflow

Here's a small shop. It crashes, or it prints garbage, depending on the day:

```c
{{#include ../../../debug/tests/programs/overflow.c:4:23}}
```

You may have seen it already. In a program with a hundred thousand lines, you wouldn't. Let's pretend. We only know that `owner` is broken in the end.

```bash
make -C ../alloc
gcc -g -o /tmp/overflow tests/programs/overflow.c
./target/release/debug -e LD_PRELOAD=$HOME/cloud-build/alloc/liballoc.so /tmp/overflow
```

(`-e` sets a variable for the program only. So it runs on *our* allocator from Part I, and the debugger doesn't.)

```text
> break add_item
breakpoint 1 at overflow.c:11
> run
thread 1 stopped at breakpoint 1: add_item (cart=0x7f046e810000, price=100) at overflow.c:11
> watch cart->owner
watching cart->owner, number 2
> delete 1
> continue
thread 1 changed cart->owner: 0x4011b8 "somebody" -> 0xfa <unreadable>
  add_item (cart=0x7f046e810000, price=250) at overflow.c:11
     10  void add_item(struct cart *cart, int price) {
->   11      cart->prices[cart->count++] = price;
> print *cart
{prices = [100, 250, 80, 40], owner = 0xfa <unreadable>, count = 5}
```

There it is. `0xfa` is 250. The fifth price has gone into an array with four places, and behind the array is `owner`. The debugger names the line, the call, and the arguments. It took six commands.

## Hunt number two: after `free`

```c
{{#include ../../../debug/tests/programs/after_free.c:4:32}}
```

`end` frees the session, but `last` still points to it, and `statistics` writes into it. The memory may belong to somebody else by then. This is called *use after free*, and it's behind a large part of all security holes in C programs.

```text
> break end
> run
> watch s->user
> continue
thread 1 changed s->user: 1 -> 0
  free_local (h=0x7f1d49c07000, page=0x7f1d48c000a0, b=0x7f1d48c10000) at alloc.c:124
    123      if (page->free == b) die("alloc: block freed twice\n");
->  124      b->next = page->free;
```

Do you recognise it? That's *our own allocator*. A free block belongs to us, and we write the list of free blocks into it. This change is fine. We go on:

```text
> continue
thread 1 changed s->user: 0 -> 7
  statistics () at after_free.c:16
     15  static void statistics(void) {
->   16      last->user = 7;
```

And there's somebody who shouldn't be there. `statistics` has just overwritten a pointer in our allocator's list. What happens if nobody notices? Continue once more:

```text
> continue
thread 1 got SIGSEGV at 0x7: alloc_small (size=<optimized out>) at alloc.c:213
    212          struct block *b = page->free;
->  213          page->free = b->next;
```

The crash comes later, in an innocent `malloc`, and at address `0x7`. That's the 7 that `statistics` wrote. If you've ever seen a crash *inside* `malloc` and blamed the C library, now you know what it usually was.

> [!NOTE]
> **What could be different**
>
> - **ASan** (`gcc -fsanitize=address`) finds both bugs by itself. It checks every access and keeps freed memory locked for a while. Try it first, whenever you can build the program again. The debugger helps when you can't, or when the value is wrong without any memory bug.
> - **Going backwards.** The tool `rr` records a run, and then you can go back in time: "who wrote this *last*?" It's the most powerful thing that has happened to debugging in years.

## What does it cost?

Five rounds, medians, in a Fedora VM on a Core Ultra 9 185H:

| | Ours | GDB 18.1 |
|---|---|---|
| Start, and stop in `main` | **96 ms** | 364 ms |
| The same, for mimalloc's stress test | **295 ms** | 357 ms |
| Each stop at a breakpoint | **0.47 ms** | 1.10 ms |
| 1,000 changes of a watched variable | **0.35 s** | 1.06 s |
| Most memory (stress test) | **45 MiB** | 64 MiB |

Before anybody celebrates: GDB does far more at each stop. It knows twenty languages, looks for scripts, and keeps track of libraries that are loaded later. And the numbers varied a lot, by up to three times between rounds. They say that ours is fast enough. They don't say that it's better.

> [!IMPORTANT]
> **Pause and predict**
>
> A single step takes 16 microseconds if the debugger and the program share one processor, and 111 if they don't. Shouldn't two processors be faster?

Only one of them ever works. While the program takes its step, the debugger sleeps, and then the other way round. With two processors, a sleeping one has to be woken up each time, and in a virtual machine that's especially slow. More hardware doesn't help if the work is a conversation.

## Exercises

1. Run the first hunt again, but stop at `main` and try `watch cart->owner` right there. Why doesn't it work, and what do you have to do first?
2. The program calls `read(fd, buffer, 7)`, and you watch `buffer`. Nothing stops! Later the debugger says that the value has changed, "but not by an instruction of the program". Why doesn't the processor notice?
3. In `stop_all`, what's the check for `is_zombie` about? The test program `crowd alone` shows it.

<details>
<summary><b>Solutions</b></summary>

1. `cart` has no value yet, or a random one, so there's nothing to follow. Step over the line with `calloc` first.
2. The kernel writes into the buffer, and it does so in its own way to the memory. The debug registers of your program only count while your program runs.
3. `main` can end with `pthread_exit` while others go on. The first thread is then dead, but its number must stay until all are done. It will never answer our request to stop, and without the check we'd wait for it forever.

</details>

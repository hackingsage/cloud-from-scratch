# Step, Next, Finish

> **Source:** `debug/src/debugger.rs` · **You'll learn:** what "the next line" means to a processor, how to step over a call, why recursion breaks the obvious solution, and how to find out what's right when nobody has written it down.

The program stands at line 21. The user types `next`, and expects line 22. What could be simpler?

```c
{{#include ../../../debug/tests/programs/steps.c:19:26}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> The first idea: look up the address of the next line, set a breakpoint there, and continue. Find three places in this function where that goes wrong.

After line 24 comes line 23, because it's a loop. After an `if`, it may be either of two. And after `return`, the next line is in a *different function*. The line that comes next is decided by the program while it runs. So we have to go along with it.

## One instruction at a time

Take single steps, until the line changes:

- We remember the line where we started.
- After each instruction, we look up the line of the new address.
- If it's another one, *and a statement begins right there*, we're done.

The last condition matters. If a call returns into the middle of a line, we don't want to stop there, but at the next beginning.

It's slow, 8 to 35 microseconds for each instruction, but a line only has a handful. What about a line that calls `printf`? That's thousands of instructions, and we don't want to see any of them.

## Over a call

A call puts the address of the following instruction on the stack, and jumps. So at the first instruction of the called function, we know exactly where it will return to. We set a hidden breakpoint there, and let the program run at full speed.

> [!IMPORTANT]
> **Pause and predict**
>
> `recursive(2)` calls `recursive(1)`, which calls `recursive(0)`. We're in the outermost one and step over the call. What reaches our hidden breakpoint first?

The *innermost* one, when it returns to the middle one. All of them return to the same address, because it's the same code. If we stopped at the first hit, the line would be right, but `n` would suddenly be 1 instead of 2.

What makes the three calls different? Each has its own piece of the stack, and deeper calls are at lower addresses. So a hit only counts if the stack is higher than when we went in. In the code, that's `above`:

```rust
{{#include ../../../debug/src/debugger.rs:finish}}
```

`finish` is the same idea on its own: run until this function has returned. The position on the stack that belongs to a call is called its **frame address**. It's constant while the function lives, and no other living call has the same. The [next chapter](callers.md) shows how to calculate it.

## All of it

```rust
{{#include ../../../debug/src/debugger.rs:step_line}}
```

(`run_handlers` in the loop is about signals. [The hunt](hunt.md) tells its story.)

`step` and `next` differ in a single place: do we want to go into the function? `step` does, but only if the function has lines. Nobody wants to end up in the machine code of `printf`.

## Who says what's right?

There's no standard that describes `next`. I wrote down what I thought was right, and it was wrong twice.

First: `nothing()` returns exactly to the address where line 23 begins, because the call was the last instruction of line 22. My rule said "after a return, that's the line where we are now", and waited for another one. Line 23 was skipped.

So I made it stop if a statement begins there. That was wrong in a new way. After `leaf(i)` in line 24, a new row of the table begins as well, for adding the result. It's still line 24, and the user saw it twice.

The right rule is simpler than both: after a return, we're in the line **of the call**, one byte *before* the return address. Then the normal comparison decides.

I didn't find that by thinking. Our tests step through a whole program, once with `step` and once with `next`, and compare each stop with GDB's. If you build something that already exists, let the existing one test yours. It's called *differential testing*, and it's one of the strongest methods that I know.

> [!WARNING]
> **Common mistake: "GDB does it, so it's right"**
>
> It's evidence, not truth. If a function has no frame pointer, GDB's `break` stops before the arguments are stored, and shows wrong ones. Ours stops after that. Where two tools differ, you've learned something in any case. Find out why, and then decide.

## What can come in between

While `next` runs over a call, anything may happen: another breakpoint, a crash, the end of the program. Then *that* is what the user must hear about, and the step is over.

Or the function never returns. With `longjmp`, a program can leave ten functions at once, past our hidden breakpoint. Then `next` behaves like `continue`. It's not nice, but honest. GDB knows `longjmp` and treats it specially.

> [!NOTE]
> **What could be different**
>
> - **A breakpoint on every line of the function**, and then `continue`. Delve does that. It needs far fewer stops, and it even works if the thread is replaced by another, which happens all the time in Go.
> - **Letting the other threads run** while one takes its steps. GDB does it. Ours stand still, so a line that waits for another thread in a loop would never end. That's a `shortcut:` in the code, and Ctrl+C gets you out.

> [!TIP]
> **Try it**
>
> ```bash
> gcc -g -o /tmp/steps tests/programs/steps.c
> gcc -g -O2 -o /tmp/steps2 tests/programs/steps.c
> ./target/release/debug /tmp/steps
> ```
>
> Set `break main`, `run`, and go through it with `step`. Then do the same with `/tmp/steps2`. In optimised code, the lines jump back and forth, and some never appear. It isn't the debugger. The compiler really has mixed them.

## Exercises

1. In `recursive`, stop at line 13 with `n` = 2, type `next`, and look at `n`. Then change `r.rsp > t.above` in `debugger.rs` to `true`, build it, and do it again.
2. What does `finish` do in `main`? Predict, then try.
3. `step` at a line such as `printf("%d", leaf(1));` stops in `leaf`, but `printf` is skipped. Which lines of code are responsible for each?

<details>
<summary><b>Solutions</b></summary>

1. First, `n` is 2 in line 14. With the change, you're in line 14 as well, but `n` is 1. `recursive(0)` was the first to return, and it returned into `recursive(1)`. `backtrace` shows that the call that you wanted to step over is still running.
2. It stops in the C library, in the function that called `main`. There's no line, only a name and a number. `continue` lets the program end.
3. `worth_entering` returns an address for `leaf`, because it has lines, and `None` for `printf`. Then `run_to` goes to the return address.

</details>

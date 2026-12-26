# One Byte

> **Source:** `debug/src/breakpoints.rs`, `debug/src/debugger.rs` · **You'll learn:** how a breakpoint works, why getting *past* it is the hard part, and how to hide what you've done.

We can stop a program at any time. But "any time" is useless. We want it to stop *there*, at one instruction out of millions.

> [!IMPORTANT]
> **Pause and predict**
>
> We could let the program take one instruction at a time and compare `rip` after each. How slow would that be? A processor does a few billion instructions per second.

I measured it: **8 microseconds** for each step, if both programs run on the same processor, and 35 if Linux spreads them over two. With three billion instructions per second, a program that takes one second would take more than six hours. We need the processor's help.

## `int3`

x86 has an instruction that was made for this. It's called `int3`, and it's a single byte: `cc`. A processor that runs into it stops, and Linux turns that into a `SIGTRAP`.

So a breakpoint is almost disappointingly simple. Remember the byte that's there, and write `cc` over it:

```rust
{{#include ../../../debug/src/breakpoints.rs:set}}
```

It has only one byte because it must fit everywhere. The shortest x86 instructions have one byte too. A longer one would damage the instruction behind it, and somebody could jump there.

And between two breakpoints, the program runs at full speed. That's why this trick has survived for more than forty years.

## Getting past it

The program has stopped. The user looks around and types `continue`.

> [!IMPORTANT]
> **Pause and predict**
>
> What does the processor do next, if we simply let it go on? There are *two* things wrong. Think of where `rip` points, and of the byte that we've overwritten.

First, `rip` is already *behind* the `int3`, in the middle of what used to be an instruction. The processor would run garbage. So we set it back by one, at once. You've seen it in `handle_signal`.

Second, the original instruction is gone. We have to put it back, but if we then let the program run, the breakpoint is gone too. So:

```rust
{{#include ../../../debug/src/breakpoints.rs:step_over}}
```

Put the byte back, take **one step**, and set the breakpoint again. The processor helps once more. It has a flag that says "stop after the next instruction".

While the byte is missing, no other thread may run, or it could pass this place without stopping. The planted mistake `others-run-during-the-step` does exactly that.

## Going on

Here's the loop behind `continue`, and in the end behind every command that lets the program run:

```rust
{{#include ../../../debug/src/debugger.rs:go}}
```

The field `reported` is worth a thought. A thread stands in front of a breakpoint's address. Did it stop there *because* of it, or is it just about to run into it? If we've told the user already, we must step over it. If we haven't, stepping over it would *lose a hit*. Only the address can't tell you which one it is.

> [!WARNING]
> **Common mistake: "I'll just check whether `rip` is at a breakpoint"**
>
> That's what I'd have written, too. It works in every test with a single thread. With sixteen, a few hits out of 1,600 would be missing. The test `no_hit_is_lost` counts them.

## Leaving no trace

Type `memory $rip 4` while you stand at a breakpoint. You see the original bytes and no `cc`:

```text
> break add
breakpoint 1 at loop.c:6
> run
thread 1 stopped at breakpoint 1: add (n=1) at loop.c:6
> memory $rip 4
0x40049d: 8b 15 91 2b                                      ...+
```

It's there, but `hide` puts the old bytes into everything that we show. A debugger that shows its own changes would only confuse you.

And when we leave, every byte must be back. Otherwise the program would run into an `int3` later. Without a debugger, nobody catches the signal, and it kills the program. Our test sets twenty breakpoints in a running program, leaves, and compares the code byte by byte.

There's one case that we can't solve. If somebody kills our *debugger* with `kill -9`, a program that it had joined keeps its `cc` bytes. Nobody is left to take them out. So take care with important programs.

> [!NOTE]
> **What could be different**
>
> - **Hardware breakpoints.** The processor has four registers that can watch addresses. They change nothing in the program, but there are only four. We save them for something better, in [the hunt](hunt.md).
> - **Running the original instruction somewhere else.** GDB can copy it to a free place, and run it there. Then the `cc` can stay, and the other threads needn't wait. But an instruction that says "jump 20 bytes from here" must be rewritten first.
> - **A program that contains `int3` itself.** Some do that on purpose, for instance in `__builtin_debugtrap()`. We have no breakpoint there, so it's the program's own signal, and it gets it. If you set a breakpoint exactly there, both must work: first ours, and then, when we step over it, the program's.

## Exercises

1. In the folder `debug`, compile `tests/programs/loop.c` with `-g`, and stop at `add`. Look at the code with `disassemble`. Then set a breakpoint in the *middle* of an instruction, for example with `break *ADDRESS` one byte after the start of a `mov`. Predict what happens when you continue.
2. Two breakpoints at the same address, and you delete one of them. Which line of code keeps the other one alive?
3. In `step_over`, why do we ask `self.patches.contains_key(&addr)` again, after the step?

<details>
<summary><b>Solutions</b></summary>

1. The processor never looks at that byte as an instruction, so it never stops there. But the byte is part of the `mov`, and we've changed it: a different address, or a different register. The program calculates something wrong, or crashes. GDB lets you do that, too. A debugger that knows about lines protects you, because those always point to the start of an instruction.
2. `*owners -= 1`, and the byte is only put back when nobody is left.
3. That one instruction may have been a system call that replaced the whole program (`exec`). Then the address belongs to somebody else, and we must not write there.

</details>

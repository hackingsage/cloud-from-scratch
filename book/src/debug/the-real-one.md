# The Real One: Delve

> **You'll learn:** to find the ideas of this part in a debugger that thousands of people use every day, what Go makes harder, two places for a first contribution, and how to talk about all this in an interview.

[Delve](https://github.com/go-delve/delve) is the debugger for Go. If you've ever pressed "Debug" in VS Code or GoLand with a Go program, that was Delve. It isn't the largest (that's GDB) or the one that's closest to ours in language. But it solves exactly our problems, its code is easy to read, and it welcomes people from outside.

All links go to version **1.28.0** from December 2026. Newer ones will look different.

## Following a breakpoint

Everything that touches the process is in [`pkg/proc/native`](https://github.com/go-delve/delve/tree/v1.28.0/pkg/proc/native), as in our `process.rs`. There's one set of files for each operating system.

- [`WriteBreakpoint`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/native/proc.go#L184) saves the original byte and writes the trap. That's our `set_breakpoint`. If it's a watchpoint, each thread gets it in its debug registers.
- [`stepInstruction`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/native/threads.go#L37) takes it out, steps, and puts it back.

> [!IMPORTANT]
> **Pause and predict**
>
> Open [`singleStep`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/native/threads_hardware_singlestep_linux.go#L10). After each step, it looks at why the thread has stopped. One case says "delayed SIGSTOP, ignore it". Do you know where that comes from?

Delve stops threads with a `SIGSTOP`. If one arrives late, it has to be told apart from others. We use `PTRACE_INTERRUPT`, and don't have this problem. We have another one instead, and Delve has it too.

## The phantom

Remember the race that showed up in one run out of thirty? A thread hits a breakpoint, but Linux reports something else first, and then the breakpoint is deleted. Look into [`stop1`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/native/proc_linux.go#L849). There's a field called `phantomBreakpointPC`, and a comment:

> "a breakpoint that was hit but we have removed before we could receive its signal"

Their cure is different. We ask Linux for signals that are waiting, *before* anybody can delete something. They clean up *afterwards*: if a trap arrives that nobody can explain, and there's no `int3` in the program itself, they set the thread back.

I found this after I had solved it on my own, and I can't tell you how good that felt. When you read real code, look for such comments. Each one is a scar, with a story behind it.

## The others

| Ours | Delve | What's different |
|---|---|---|
| `entry`: where a function's work begins | [`FirstPCAfterPrologue`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/bininfo.go#L399) | Go marks the place in the line table. If it's missing, Delve reads the machine code |
| `callers` | [`stackIterator.Next`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/stack.go#L266) | Go has many small stacks and can move them. A backtrace may have to switch to another one in the middle |
| the `match` in `apply` | [`executeFrameRegRule`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/stack.go#L810) | nearly nothing. It's the same table |
| `step_line` | [`next`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/target_exec.go#L722) | a breakpoint on *every line* of the function, instead of single steps |
| `add_watch`, and the end of a local variable | [`SetWatchpoint`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/breakpoints.go#L715), [`stackwatch.go`](https://github.com/go-delve/delve/blob/v1.28.0/pkg/proc/stackwatch.go) | if Go moves the stack, the watchpoint must move along |
| threads | goroutines | thousands of them on a few threads. `next` must follow the *goroutine*, wherever it goes on |

The last row is the reason why Go needs its own debugger. GDB sees threads. A Go programmer has never seen one.

## Build it and run its tests

You need Go. On Fedora, that's `sudo dnf install golang`.

```bash
git clone --branch v1.28.0 https://github.com/go-delve/delve ~/cloud-build/delve
cd ~/cloud-build/delve
go build -o ~/cloud-build/dlv ./cmd/dlv
go test ./pkg/proc -run "Test(Breakpoint|Next|Stack|Step|Watch)"
```

Building took me a minute, and these tests 40 seconds. The folder `_fixtures` has more than 200 small programs to debug. You know this idea: ours is called `tests/programs`.

> [!TIP]
> **Try it**
>
> Break it! In `stepInstruction`, comment out the lines that write the breakpoint back, and run the tests again. Which one notices?

## Your first contribution

These were accepted recently, from people whose *first* contribution to the project it was:

| Project | Change | Lines |
|---|---|---|
| Delve | [Clearer wording in the help](https://github.com/go-delve/delve/pull/4437) | 4 |
| Delve | [Don't read units that are cut off](https://github.com/go-delve/delve/pull/4470) | 30 |
| gimli | [Check the row before using it](https://github.com/gimli-rs/gimli/pull/941) | 57 |

The second one is close to our test with damaged files. A debugger reads files that anybody could have made, and each place that trusts them too much is a bug that you can find.

**[gimli](https://github.com/gimli-rs/gimli)** is the library that reads DWARF for us. It's in Rust, and much smaller than Delve. Its rules say that it should *never panic*, and that it wants an issue for every panic that you find. Our `strange.rs` already has everything for such a search: take a program, damage it at random, and ask questions. Nobody has to give you permission to look for bugs.

How to begin:

1. **Use it, and write down what surprises you.** A wrong number, a confusing message, or an example in the documentation that doesn't work.
2. **Read the open issues** ([Delve](https://github.com/go-delve/delve/issues), [gimli](https://github.com/gimli-rs/gimli/issues)), and reproduce one. With Delve, look at those with the label `kind/bug` for your own system. A small program that shows the problem is a real contribution.
3. **Write the test first.** Delve only accepts changes with one.
4. **Look at the form.** Delve wants the first line of a commit like this: `proc: what changed`.

> [!WARNING]
> **Delve has rules for AI, and they're strict**
>
> Read its [AI policy](https://github.com/go-delve/delve/blob/v1.28.0/Documentation/AI/AI_POLICY.md) before you send anything. In short: say which tool you used and for what. If a tool wrote the code, it may only be for an issue that the maintainers have **accepted**, and you must have tried it yourself. Anything else is closed.
>
> That's fair. Reading a change takes a maintainer longer than producing one takes a machine. So do the work yourself, and use tools to understand. After this part, you can.

## Questions that you may hear in an interview

Say your answer out loud before you open it.

<details>
<summary><b>1. How does a breakpoint work?</b></summary>

The debugger replaces the first byte of an instruction with `int3`. The processor stops there, the kernel turns that into a signal, and the debugger hears about it first. To go on, it puts the byte back, steps one instruction, and sets the breakpoint again.

</details>

<details>
<summary><b>2. What can go wrong with that in a program with threads?</b></summary>

While the original byte is back, another thread can run past without stopping, so all others must stand still. And several threads can hit it at once, so their events must be kept and not lost.

</details>

<details>
<summary><b>3. What's the difference between a software and a hardware breakpoint?</b></summary>

The first changes the program's code. You can have any number, but only for code. The second uses registers of the processor, which compare addresses. There are only four on x86, but they also notice when *data* is written, at full speed.

</details>

<details>
<summary><b>4. How does a debugger know the line for an address?</b></summary>

The compiler writes a table, with an entry whenever the line changes, sorted by address. The debugger looks for the last entry that isn't behind the address. In a library or a movable program, it first subtracts the place where the file was loaded.

</details>

<details>
<summary><b>5. How is a backtrace made if the program was compiled without frame pointers?</b></summary>

With the rules in `.eh_frame`. For each address, they say how to calculate the frame address and where the return address and saved registers are. You apply them again and again until you reach the first function.

</details>

<details>
<summary><b>6. Why does the debugger say "optimized out"?</b></summary>

The compiler keeps a variable only as long as somebody needs it, and then uses the register for something else. The debug information has no place for it at this address. The honest answer is that the value doesn't exist any more.

</details>

<details>
<summary><b>7. A variable is overwritten, and you don't know by whom. What do you do?</b></summary>

If I can build the program again: ASan. Otherwise a watchpoint on its address, and let it run. The debugger stops right behind the instruction that writes. If it happens too rarely, I'd record the program with `rr` and go backwards.

</details>

<details>
<summary><b>8. Why is <code>next</code> harder than it looks?</b></summary>

The next line depends on what the program does: loops, branches, returns. Calls must be skipped, and with recursion the same return address is reached by the wrong call first. You have to compare the frame. Exceptions and `longjmp` can leave the function in other ways.

</details>

<details>
<summary><b>9. What does <code>ptrace</code> do, and what are its costs?</b></summary>

It lets one process hold another: stop it, read and change registers and memory, step, and hear about its signals first. Each stop costs several switches between the processes and the kernel, so many microseconds. That's why you use it for debugging and not for watching a server. For that, there's eBPF.

</details>

<details>
<summary><b>10. Tell me about a hard bug that you've found.</b></summary>

They want a story here, and it must be your own. Take one from your own work with this book. Say what you saw, what you believed first, how you made it happen again, what the cause was, and how you know that it's really gone.

</details>

## What you've built

The four questions of a systems engineer:

1. **Who owns this?** The program does. We only borrow it, and give back every byte.
2. **What does it cost?** A step is a conversation between two processes. So let the program run whenever you can.
3. **What if it stops right here?** Between hitting a breakpoint and telling us about it, for instance.
4. **How would I know?** Ask somebody who knows, a hundred times: at 54,383 addresses, after every instruction, with every variable. And if you *can't* know something, say so.

In the next part, we'll build something that never stops: an async runtime.

# Project 2, the debugger: design

Status: approved by Arul on 2026-12-26, with approach A.

Part of [A Cloud From Scratch](2026-12-26-cloud-from-scratch-design.md). Its rules for the repo, the book, dependencies and measurements apply here too.

## What and why

`debug` stops a running program where you say, and shows where it is, how it got there and what its variables hold. It teaches how one process
controls another, what a compiler writes down about a program, and what the processor offers for it.

**Decided by Arul:** a debugger, in Rust, as project 2. The rest is Claude's proposal.

### Goals

- It debugs C programs built by GCC, with `-O0` and `-O2`, with several threads, and inside shared libraries.
- It finds a real memory bug in a program that runs on our allocator from project 1.
- When it can't know something, it says so. A wrong value is worse than none.

### Non-goals

- Other languages than C. Rust and C++ programs will partly work, without any promise.
- Calling functions of the program, changing variables, conditions on breakpoints, and a graphical interface.
- Core dumps, debugging over a network, going backwards, and libraries that a program loads later with `dlopen`.
- Finding debug information that isn't in the file itself.

### What would make it a failure

- It shows a wrong line or value without a warning.
- It leaves a program broken after it lets go of it.
- It crashes on a strange program. That's exactly when somebody needs it.

## Approaches

| | Trade-off | |
|---|---|---|
| A. Libraries read the file formats, we do everything else | `gimli` and `object` decode the bytes. Finding lines, variables and callers with them is ours, and so is all control of the process | **Picked by Arul** |
| B. Read the debug information by hand too | Teaches the format (DWARF) down to the bit, but costs several chapters about decoding numbers | |
| C. Libraries for lines and callers as well | Quick, but the two most interesting parts would be somebody else's | |

## What it looks like

```text
$ debug ./shop
> break add_item
breakpoint 1 at shop.c:12
> run
thread 1 stopped at breakpoint 1: add_item (cart=0x7f12a0400040, price=250) at shop.c:12
   11  void add_item(struct cart *cart, int price) {
-> 12      cart->prices[cart->count++] = price;
> print *cart
{prices = [100, 250, 80, 40], owner = 0x7f12a0400090, count = 4}
> watch cart->owner
> continue
thread 1 changed cart->owner: 0x7f12a0400090 -> 0x7f12000000fa
add_item at shop.c:12
```

The last lines are the point of the project. The fifth price was written over the pointer behind the array, and the debugger names the line.

| Commands | |
|---|---|
| `run`, `continue`, `step`, `next`, `finish`, `stepi` | let it go on, until something or for a piece |
| `break PLACE`, `watch PLACE`, `delete N`, `breakpoints` | a place is `function`, `file:line` or `*address` |
| `backtrace`, `frame N`, `threads`, `thread N` | where am I? |
| `print PLACE`, `locals`, `registers`, `memory ADDRESS COUNT`, `disassemble` | fields, `[n]`, `*` and `->` work in `print` and `watch`, sums don't |
| `detach`, `quit`, `help` | |

`debug PROGRAM ARGS...` starts a program, and `debug -p PID` joins a running one. Ctrl+C stops the program, not the debugger. Commands can come from a pipe, which the tests use.

## How it works

```mermaid
flowchart LR
    U["commands"] --> D["debugger"]
    D -- "ptrace: stop, go, registers, memory" --> P["the program"]
    P -- "it stopped, because..." --> D
    F["debug information in the file"] --> D
```

- **Breakpoints** replace one byte of the program with the instruction `int3`. To go on, we put the old byte back, take one step, and set it again.
  Other threads stand still during that step, or they could run past the place.
- **What we show is what was there:** `memory` and `disassemble` never show our `int3`.
- **Addresses:** programs and libraries are loaded at a different place each time. We read where from `/proc/PID/maps`, once the loader is done.
- **Lines** come from the file's line table. `step` goes on to another line, and into functions that have lines. `next` recognises its own function call by the
  stack frame, so recursion doesn't fool it.
- **Callers:** we follow the rules in `.eh_frame`, which also exist for optimised code and most libraries without debug information. Frame pointers are only the book's first, failing attempt.
- **Variables:** in optimised code, a variable lives in different places from line to line, or nowhere. Then we print `<optimized out>`.
- **Watchpoints** use the processor's four debug registers, so the program runs at full speed. They cover up to 8 bytes each, and all threads. A watched local variable is
  dropped when its function returns.
- **Threads:** when one stops, all stop. New ones are found by themselves.
- **Signals** go on to the program, except the ones that we caused. Crashes stop it first, so you can look around.
- **`fork`:** the child gets a copy of our `int3` bytes, and would die from them. So we take them out of it and let it go.
- **Letting go:** `detach` and `quit` remove every breakpoint first. A program that we started ends with the debugger. If the debugger itself is killed, a program that it had joined keeps the `int3` bytes. The book says so.

Dependencies: `gimli`, `object`, `nix` for system calls, and `iced-x86` for `disassemble`. Everything else is ours.

## Tests

- **Against GDB:** for a set of small programs, with `-O0` and `-O2`, fixed and movable addresses, both debuggers stop at the same places, and lines, callers and variables must match. Where GDB knows more,
  ours must say that it doesn't know.
- **A program we didn't write:** mimalloc's stress test, with its threads. Breakpoints in it, backtraces from every thread, and at the end it must still pass.
- **With project 1:** a program with an overflow and one with a use after free, both on `liballoc.so`. `watch` must name the guilty line.
- **Nothing left behind:** after `detach`, the program's code is byte for byte as before, and it runs to its end.
- **Races:** 16 threads run over the same breakpoint. No hit is lost, and none is counted twice.
- **Strange input:** programs without debug information, cut off or damaged files, a program that ends or is killed while we look at it. Always a message, never a panic.
- **Planted mistakes**, as in project 1: for example forgetting to step the address back after `int3`, letting other threads run during the step, or keeping `int3` in a forked child.

**Measured:** what a breakpoint costs each time it's hit, watching a variable with a debug register against stepping through the program, and the start with a large program. GDB is measured next to it.

## Chapters

1. Taking Control: `ptrace`, stops, registers and memory
2. One Byte: breakpoints, and how to get past them
3. From Addresses to Lines: what the compiler wrote down
4. Step, Next, Finish: what "one line further" means
5. Who Called Me? Following the stack, first wrongly
6. What's in a Variable: types, places, and "optimised out"
7. Threads, Watchpoints and a Memory Bug: the hunt with project 1
8. The Real One: Delve, a first contribution, and interview questions

**The Real One is Delve**, not BugStalker as first planned. Delve is Go's debugger and solves the same problems. From June to December 2026, it merged 36 changes from outside contributors, and BugStalker merged none.
The chapter also shows `gimli`, which we use ourselves. It's in Rust, it's smaller, and it merges changes from outside too.

## What we checked on 2026-12-26

- In the Fedora VM, a normal user may debug their own programs, start them and join them. No root is needed.
- The debug registers work there, although it's a virtual machine: three of three tries stopped at the write.
- GCC 16 writes DWARF version 5, and GCC 13 on Ubuntu 24.04, where GitHub runs the tests, writes version 5 too.
- GitHub's machines are not checked. If debug registers don't work there, that test must say so loudly, and it runs in the VM.

## Done when

- Everything above works, and all tests pass in the VM and in an Ubuntu 24.04 container.
- The eight chapters are written, their commands and exercises were tried, and the links check out.
- The numbers come from this laptop, next to GDB's.
- An independent review is done, and its important findings are fixed.

## Needed from Arul

Approval of this design, and a yes before it's pushed. Nothing has to be installed.

## Left to the builder

File layout, the exact text of messages, the test programs and the limits for large arrays and long strings.

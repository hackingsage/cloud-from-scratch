# From Addresses to Lines

> **Source:** `debug/src/image.rs`, `debug/src/lines.rs` · **You'll learn:** what `-g` writes down, how to find the line of an address and back, where libraries are, and what optimisation does to all that.

`break *0x4004ba` works. Nobody wants to type it. We want `break add_item` and `break shop.c:19`. The processor has never heard of either. But the compiler knew, and with `-g` it tells us.

## What the compiler wrote down

A program file consists of sections. Some are the program itself. Others begin with `.debug` and are never loaded. Their format is called **DWARF**. (The format of the file is called ELF. Yes.) We need two of them.

**The line table** is a long list that says "from this address on, it's this line":

```text
File name       Line number    Starting address    Stmt
shop.c                   18            0x4004ba       x
shop.c                   19            0x4004c9       x
shop.c                   19            0x4004d0       x
shop.c                   19            0x4004da       x
shop.c                   20            0x4004e6       x
```

You can see it yourself with `readelf --debug-dump=decodedline /tmp/shop`. `Stmt` means "a statement begins here, and it's a good place to stop".

**The tree of entries** describes everything that has a name: functions, variables, types. Here's the beginning of `add_item`:

```text
DW_AT_name        : add_item
DW_AT_decl_line   : 18
DW_AT_low_pc      : 0x4004ba
DW_AT_high_pc     : 0x4c
```

Both are packed very tightly. The library `gimli` unpacks them for us. What they *mean* is up to us.

```rust
{{#include ../../../debug/src/lines.rs:read_table}}
```

## Which line is this?

Find the last row whose address isn't larger than ours. That's a binary search, and a few traps:

```rust
{{#include ../../../debug/src/lines.rs:line_at}}
```

A piece of code ends somewhere, and behind it there's nothing. Without the special row at the end (`NO_FILE`), any address behind the program would belong to its last line.

## Where does a function begin?

> [!IMPORTANT]
> **Pause and predict**
>
> `break add_item` could simply stop at the function's first address, `0x4004ba`. Then you look at its arguments, and they're garbage. Why?

A function without optimisation begins by *storing* its arguments on the stack. The debug information says where they'll be **afterwards**. If you stop at the very first instruction, they aren't there yet. So we stop at the second row of the function:

```rust
{{#include ../../../debug/src/lines.rs:entry}}
```

With optimisation, the compiler describes exactly where each argument is at every single instruction, and the first one is fine.

## Everything is somewhere else

One more thing is missing. The file says `0x4004ba`. In memory, the function may be at `0x55d0a3e014ba`. Most programs, and all libraries, can be loaded *anywhere*, and Linux picks a different place each time, so that attackers can't know it.

The file `/proc/PID/maps` says where each one ended up. The difference is the same for the whole file. We call it the `bias`:

```rust
{{#include ../../../debug/src/image.rs:load}}
```

We can only read this once the libraries are there, and the program loads them itself, in its first instructions. So we let it run until it's done with that, and stop at its *entry point*. The kernel tells the program where that is, and we read the same note:

```rust
{{#include ../../../debug/src/debugger.rs:begin}}
```

> [!WARNING]
> **Common mistake: stopping the search too early**
>
> My first version looked for `calloc` in all files, and took the first ones that had it. On Fedora, the program loader contains a small `calloc` of its own, *with* debug information. So we stopped there and never looked into the C library. `break calloc` seemed to work, and never stopped. Each file must be searched for itself.

## When functions disappear

With `-O2`, the compiler copies small functions into their callers. That's called **inlining**. The function `twice` in `tests/programs/inline.c` exists three times then, and is never called. For the reader of a backtrace, it should still be there. So the tree has an entry for each copy, with its addresses and the line of the "call":

```text
> break twice
breakpoint 1 at inline.c:6 and 2 places more
```

Which functions is an address in? The innermost copy, then the one around it, until we reach a real one:

```rust
{{#include ../../../debug/src/lines.rs:functions_at}}
```

Why so complicated? Because I compared us with GDB at **every single address** of a program that we didn't write, mimalloc's stress test: 54,383 of them. The line was the same in 99.6%, but in 4% we were missing a function. It turned out that GCC sometimes says "this copy begins here" and in the next breath "it has zero bytes". GDB repairs that by guessing how long it is. Sometimes that's wrong, and the backtrace names a function that doesn't contain the line it shows. We guess too, but let the line decide between several candidates. We still differ in 3.6%, now mostly on purpose.

> [!NOTE]
> **What could be different**
>
> - **`addr2line`** is a library that does all of this chapter in one call. For a real project, take it. For learning, you'd miss the most interesting part.
> - **Debug information in a separate file.** Distributions strip it from their programs, and offer it for download. GDB fetches it by itself (`debuginfod`). We don't, so functions of the C library only have a name and no line.

> [!TIP]
> **Try it**
>
> ```bash
> gcc -g -o /tmp/shop tests/programs/shop.c
> ./target/release/debug /tmp/shop
> ```
>
> Then `break shop.c:28`, which is an empty line. What does the debugger say? Now `break puts`, before and after `start`. What's the difference?

## Exercises

1. A `for` line has code in three places: the start, the condition, and the step. Where should `break` stop, and how often? Look at `addresses_of` in `lines.rs`, and try it with `sum` in `shop.c`.
2. Compile `shop.c` *without* `-g`. What still works, and where do the names come from? And with `gcc -s`?
3. Change a source file after compiling it, but before debugging. What will you see? What does our debugger do about it?

<details>
<summary><b>Solutions</b></summary>

1. Once, at the start of the loop. GDB does the same. If you want to stop in each round, choose a line inside of the loop. `addresses_of` takes only the lowest address for each function.
2. `break add_item` works, but there's no line and no argument. The name comes from the *symbol table*, which the linker needs. `-s` removes that as well, and then only addresses are left.
3. You'd see the wrong lines, because the table only has numbers. We compare the times of both files, and warn you once.

</details>

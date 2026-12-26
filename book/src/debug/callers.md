# Who Called Me?

> **Source:** `debug/src/unwind.rs`, `debug/src/expression.rs` · **You'll learn:** how the stack is built, the easy way to follow it and how it lies, the rules that the compiler writes down for each instruction, and why the address behind a call is one too many.

The program has crashed in a function that's called from forty places. Which one was it? A **backtrace** answers that:

```text
#0  bottom (n=5) at deep_bottom.c:4
#1  middle (n=0, next=0x400669 <bottom>) at deep_middle.c:4
#2  recursive (n=0) at deep.c:18
#3  recursive (n=1) at deep.c:18
...
#7  main () at deep.c:42
```

It's probably the most useful thing that a debugger prints. And nobody has *stored* this list anywhere. We have to reconstruct it from what's on the stack.

## The easy way

A call pushes the return address. Many functions then begin with two instructions:

```text
push %rbp          save the caller's rbp
mov  %rsp,%rbp     from now on, rbp marks this frame
```

So `rbp` points to a place that holds the caller's `rbp`, and right above that is the return address. The saved `rbp` leads to the next frame, and so on. It's a linked list, right through the stack:

```text
  rbp ──► [ caller's rbp ] ──► [ its caller's rbp ] ──► ...
          [ return address ]   [ return address   ]
```

You could write that in ten lines. Many people have.

> [!IMPORTANT]
> **Pause and predict**
>
> The compiler needs `rbp` for that and nothing else. With `-O2`, it wants every register that it can get. What will our ten lines do then? Crash?

It's worse. I compiled the same program with `-O2` and stopped at the same place, in `bottom`:

```text
rbp   0x7ffc08ae6110
rsp   0x7ffc08ae5fd8
> memory $rbp 16
0x7ffc08ae6110: 70 61 ae 08 fc 7f 00 00 98 37 14 ab 41 7f 00 00
```

That looks *perfect*: an address on the stack, and next to it a return address, `0x7f41ab143798`. But that one lies in the C library. `bottom`, `middle` and `recursive` don't use `rbp`, so it's still what somebody left there before `main`. Our list would say "`bottom` was called by the C library", and three functions would be missing, without any warning.

A wrong answer that looks right is the worst thing that a debugger can give you.

## The rules

The compiler knows at each instruction what it has done to the stack. So it writes it down, in a section called `.eh_frame`. For `middle`, with `-O2`:

```text
   LOC           CFA      rbx   ra
0x4005a0       rsp+8    u     c-8
0x4005a1       rsp+16   c-16  c-8
0x4005d2       rsp+128  c-16  c-8
0x4006c5       rsp+16   c-16  c-8
0x4006c6       rsp+8    c-16  c-8
```

(That's `readelf --debug-dump=frames-interp`, a bit shortened.)

Read the third line like this. From address `0x4005d2` on, the frame address (**CFA**, *canonical frame address*) is `rsp` plus 128. The caller's `rbx` is stored 16 bytes below that, and the return address (`ra`) 8 bytes below.

There's a line for each change. After the first `push`, the stack is 8 bytes lower, so the rule says 16 instead of 8. That's why it works at *every* instruction, even in the middle of the first and last ones of a function, where frame pointers are always wrong.

> [!NOTE]
> **Why does even an optimised program without `-g` have these rules?**
>
> For C++. If a function throws an exception, the program itself must find its way back up the stack, while it runs. The rules are for that, and so they're a real part of the program (`eh` means *exception handling*). C programs get them too, because an exception may have to pass through. We're just reading along.

## Following them

`undo` answers one question: given the registers of a frame, which registers did its *caller* have?

```rust
{{#include ../../../debug/src/unwind.rs:apply}}
```

And `callers` asks it again and again:

```rust
{{#include ../../../debug/src/unwind.rs:callers}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> For the caller, we don't look up the address that we found, but the one *before* it (`pc - 1`). Why?

The address on the stack is the one *behind* the call, where the program will go on. That may be the next line already. If the function never returns, as with `abort()`, the compiler puts nothing behind the call, and the address belongs to the *next function in the file*. One byte earlier, we're certainly still in the call.

There's one exception, and it's in the code. If the kernel interrupted a function to run a signal handler, there was no call. Then the address is exactly the instruction that comes next.

## What's lost

A function must leave `rbx`, `rbp` and `r12` to `r15` as it found them. All the others it may overwrite. So if a caller had something in `rcx`, it's gone, and we say `None`.

It would be easy to pass on the current value instead. It would even be right sometimes. We planted exactly that mistake, and none of the comparisons with GDB noticed, because GCC avoids such places in its descriptions. Now there's a test of its own.

## When it ends

The first function of each thread says that its return address is *undefined*. That's the regular end. All others need a sentence that the user can understand:

- **The address belongs to no file.** Somebody has overwritten the stack, or the code was generated while the program ran.
- **A caller lies deeper than its callee.** That's impossible. Without this check, a damaged stack can send us around in circles.
- **There are no rules.** The C library leaves them out on purpose where it starts threads. If the program has just been stopped there, we look at the top of the stack. If there's an address, *and* a call instruction right before it, we take that as a guess. And we write that it's one.

What's certain is shown in any case. Seven good frames are worth a lot, even if the eighth is missing.

> [!TIP]
> **Try it**
>
> ```bash
> cd tests/programs
> gcc -g -O2 -o /tmp/deep deep.c deep_middle.c deep_bottom.c
> ../../target/release/debug /tmp/deep
> ```
>
> Set `break compare`, `run`, `backtrace`. Between `main` and `compare`, you see the insides of `qsort`. The C library has no lines here, but it does have rules.

> [!NOTE]
> **What could be different**
>
> - **Frame pointers after all.** They're simple and very fast to follow. Tools that take a thousand samples per second (*profilers*) can't evaluate rules each time. So Fedora and Ubuntu now compile their packages with frame pointers again.
> - **A shadow stack.** Newer processors keep a second, protected copy of all return addresses. It's meant against attacks, and a gift to debuggers.

## Exercises

1. Stop in `bottom` with the version without `-O2`, and follow the frame pointers by hand, with `registers` and `memory $rbp 16`. How many frames do you get before you're in the C library?
2. `apply` treats `rsp` specially: without a rule, it's the CFA. Why is that right?
3. A program calls a function through a pointer that's 0. `rip` is then 0, and no file knows this address. How do we find the caller anyway? Look at `undo`.

<details>
<summary><b>Solutions</b></summary>

1. All eight, up to `main`. Remember to turn the bytes around: `4f 06 40 00` is `0x40064f`. Without optimisation, frame pointers are fine.
2. That's how the CFA is defined: the value of `rsp` in the caller, just before the call instruction. When the function has returned, that's what `rsp` is again.
3. The jump to 0 failed at once, so nothing has touched the stack since the call. The return address is right on top. Try it with `tests/programs/nowhere.c`.

</details>

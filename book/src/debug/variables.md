# What's in a Variable

> **Source:** `debug/src/types.rs`, `debug/src/values.rs`, `debug/src/expression.rs` · **You'll learn:** how a debugger knows types, why a variable has no fixed place, a tiny programming language that's hidden in every program, and why "I don't know" is a good answer.

```text
> print *cart
{prices = [100, 250, 80, 0], owner = 0x4011f0 "somebody", count = 3}
```

In memory, that's 32 bytes in a row. Nothing in there says where `prices` ends, or that the 3 is a count. To print it, we need two answers: *where* is it, and *what* is it?

## What is it?

Types are in the tree of entries, and refer to each other:

```text
variable "cart" ──► pointer ──► const ──► struct "cart", 32 bytes
                                           ├─ "prices"  at 0   ──► array of 4 ──► int
                                           ├─ "owner"   at 16  ──► pointer ──► char
                                           └─ "count"   at 24  ──► int
```

> [!IMPORTANT]
> **Pause and predict**
>
> It would be natural to read the whole type into a tree of our own, once. With `struct node { struct node *next; }`, what happens?

It never ends. Types can contain themselves, through pointers. So a `TypeRef` is only the *place* where a type is described, and `kind` looks at one level when somebody asks:

```rust
{{#include ../../../debug/src/types.rs:kind}}
```

`typedef`, `const` and `volatile` are entries of their own, and we go through them. A struct that's only declared here (`struct opaque;`) is looked up by name in the other files of the program.

## Where is it?

Without optimisation, that's easy: each variable has its place on the stack for as long as the function runs. With `-O2`, a variable is in a register, then in another one, then on the stack while a function is called, and then nowhere, because nobody needs it any more. `Where is n?` only makes sense together with `at which instruction?`

So the compiler writes a *list*: from this address to that one, it's there. And "there" is not a simple number. It's a small **program**:

```text
DW_OP_fbreg -36                     36 bytes below the frame's base
DW_OP_reg5                          in register 5
DW_OP_breg3 8, DW_OP_deref          follow the pointer that's 8 bytes behind register 3
DW_OP_reg0, DW_OP_piece 8,
DW_OP_reg1, DW_OP_piece 8           the first half in one register, the second in another
```

It's a language for a machine with a stack, with addition, jumps and all. Every program compiled with `-g` carries thousands of these around. `gimli` runs them, but it knows neither registers nor memory. So it stops and asks:

```rust
{{#include ../../../debug/src/expression.rs:evaluate}}
```

The result is one place, or several pieces that we put together. A piece can be missing:

```rust
{{#include ../../../debug/src/values.rs:assemble}}
```

## "I don't know"

Look at `list` in this session with an optimised program:

```text
thread 1 stopped at breakpoint 1: average (list=0x11f0c070, count=0x7ffc66a829cc) at optimized.c:12
> next
thread 1 stopped: average (list=<optimized out>, count=0x7ffc66a829cc) at optimized.c:14
```

`list` is only used to start the loop. After that, its register is used for `i`. The old value is *gone*. We could still print what's in the register, and it would be a valid address of a real element. It just wouldn't be `list`.

This is the most important rule in this part: **a wrong value is worse than none.** You'd build an hour of thinking on it. In code, it means that every value can be `Gone`, with the reason, and that nothing on the way may replace that by a zero.

How do we know that we keep to it? At 60 instructions in a row, in three functions and their callers, our test compares each variable with GDB. With `-O2`, GDB knew 969 values. Ours knew 863 of them, and *none was different*. For the rest it says `<optimized out>`. GDB finds some of those by asking the caller what it had passed on, and we don't.

> [!WARNING]
> **Common mistake: two ways to count**
>
> A bit field such as `signed int minus : 5` begins in the middle of a byte. DWARF 5 counts the bits from the start of the struct. DWARF 4 counts them from the *other end*, how many bits are above it. My first version read both in the same way. It printed -3, and the right value was -9. No error, no warning. The comparison with GDB found it, because one of its three builds uses `-gdwarf-4`.

> [!WARNING]
> **Common mistake: a zero in disguise**
>
> We had this rule from the first day, and still broke it. In `int m[n][n]`, the size of a row is only known while the program runs. Our function for sizes returned 0 for "I don't know". So all rows began at the same address, and `print m` showed the first row again and again. It looked entirely normal. Another reader found it. Now the function returns an `Option`, and the compiler makes everybody who asks for a size think about `None`.

## Finding a part

`cart->prices[2]` is a path: follow a pointer, take a field, take an element. Each step gives a new place and a new type:

```rust
{{#include ../../../debug/src/values.rs:select}}
```

Most of this function are error messages, and that's on purpose. "There are 4 elements" helps somebody. "Invalid expression" doesn't.

## Which `i`?

A function can have several variables with the same name, in blocks inside of each other. C takes the innermost, and so do we. `variables` collects only the blocks that contain the current address, and sorts them by depth:

```rust
{{#include ../../../debug/src/values.rs:variables}}
```

> [!TIP]
> **Try it**
>
> ```bash
> gcc -g -o /tmp/types tests/programs/types.c tests/programs/types_other.c
> ./target/release/debug /tmp/types
> ```
>
> Set `break stop_here`, `run`, `frame 1`, `locals`. Then `print all.next->name` and `print matrix[1][2]`. What does `print all.next->next->next` say?

> [!NOTE]
> **What could be different**
>
> - **Whole expressions**, such as `print cart->count * 2`. GDB contains half a C compiler for that, and can even call the functions of your program. That's powerful, and dangerous: the function really runs and changes things.
> - **Printing for people.** For a hash table, you want to see its keys, and not its buckets. GDB and LLDB let you write small scripts for such types.
> - **Variables that every thread has for itself** (`__thread`) need help from the C library to find them. Ours says that it can't.

## Exercises

1. `print to_int[2]` works, although `to_int` is a pointer and not an array. Which line of `select` does that? Why can't it warn you if the index is too large?
2. A `char` array may have no zero byte at the end. What do we print then? And for a `char *` that points to a bad address?
3. Why does `kind` stop after 64 `typedef`s? Nobody writes that many.

<details>
<summary><b>Solutions</b></summary>

1. `(Step::Index(i), Kind::Pointer(target))`. A pointer doesn't know how many elements are behind it. That's C's oldest problem, and the reason for the next chapter.
2. The whole array, and nothing behind it, because its size is known. For the pointer: `0x1 <unreadable>`. Everything around it is still printed.
3. A *damaged* file may contain a `typedef` that refers to itself. Our tests change random bytes in 2,100 copies of a program, and ask for everything. No copy may crash the debugger or keep it busy forever.

</details>

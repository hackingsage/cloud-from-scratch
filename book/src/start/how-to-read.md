# How to Read This Book

Imagine I'm sitting next to you, with the code open on a shared screen. I'll show you something, ask you what you think happens next, and *then* explain it. Please really stop at these questions. Predicting, and sometimes being wrong, is where most of the learning happens.

## The boxes

> [!IMPORTANT]
> **Pause and predict**
>
> A question for you, before I give the answer. The answer follows right after the box.

> [!WARNING]
> **Common mistake**
>
> Something that bites almost everyone the first time.

> [!NOTE]
> **What could be different**
>
> Every decision has alternatives. These boxes say what else we could have done, and why we didn't. In interviews and design reviews, this is the part that people ask about.

> [!TIP]
> **Try it**
>
> A command to run right now.

Each chapter ends with **exercises**. Their solutions are folded away:

<details>
<summary><b>Solution (click to expand)</b></summary>

Try for 15 minutes before you open these. The struggle is what makes the answer stick.

</details>

## How to work through a chapter

1. Open the source file that the chapter names next to the text.
2. Run every "Try it" box.
3. Do at least the first two exercises.
4. Write down in three sentences what you learned, and one thing that you're still unsure about.

> [!TIP]
> **Break things on purpose**
>
> The fastest way to understand why a line exists is to delete it, and run the tests. `git checkout -- .` undoes everything that you changed. In this book it works especially well, because the tests were built to notice: we [planted mistakes](../alloc/proof.md) ourselves, to be sure.

## If you want a job in this field

Reading isn't enough, and I'd rather say so now. An interviewer will ask *why* the code does what it does. After each chapter, close the book and explain its main idea out loud, as if to a friend. If you get stuck halfway, you've found what to read again.

Then rebuild one piece yourself, without looking. For the allocator, take `size_class`, or `heap_collect`. The tests will tell you whether it's right.

## Conventions

- Commands are for a **Linux** shell, and start in the folder that the text names.
- "KiB" is 1,024 bytes and "MiB" is 1,024 KiB.
- "Linux" means the kernel, the part that hands out memory, files and processor time. "The C library" is glibc, the code between a program and the kernel.

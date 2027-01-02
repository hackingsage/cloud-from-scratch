# Readers Next to a Writer

> **Source:** `store/src/pages.rs`, `store/tests/readers.rs` · **You'll learn:** how somebody can read for an hour while others write, without waiting and without seeing anything change, and why that makes the log grow.

Somebody adds up all accounts of a bank. That takes a minute. Meanwhile, Mira sends Arul 100.

> [!IMPORTANT]
> **Pause and predict**
>
> The sum goes from A to Z. It has passed Arul already, and Mira comes at the end. What's wrong with the result?

100 are missing. Arul was counted before, and Mira after. Each number was right at its moment, but together they never existed.

The simple way: nobody writes while somebody reads. Then the bank stands still for a minute. The better way: whoever reads sees **one moment**, and everything that happens later is invisible. That's called a *snapshot*.

And we get it nearly for free.

## The log is a history

Remember: a changed page doesn't replace the old one. It goes to the end of the log. So the older versions are all still there:

```text
tree's file:  page 5 (old)   page 9
log:          1: page 5     2: page 9     3: page 5     4: page 7
                                 ↑
                       a reader began here
```

A reader only has to remember *how long the log was* when it began. For each page, it takes the newest version up to there. If there's none, it takes the one from the tree's file. Here, it sees page 5 from entry 1, and page 9 from entry 2. Entries 3 and 4 come from the future, and it ignores them.

```rust
{{#include ../../../store/src/pages.rs:read}}
```

No reader ever waits for the writer, and the writer for no reader (with one short exception that comes below). In a test, four threads moved money, and four others added up all accounts at the same time. In five seconds, there were 4,544 transfers and 141,268 complete sums, and every sum was right.

## Not too early

When may a reader see a new commit? When it's in the log? No: when the *disk* has it. Otherwise, somebody sees a payment, sends the goods, and then the power takes the payment back.

But the next *writer* may go on from it at once. And with that, we get something wonderful:

```rust
{{#include ../../../store/src/pages.rs:saved}}
```

While the disk is busy saving for one commit, others put theirs into the log. When it's done, the next save is for all of them together. That's **group commit**. 16 threads made 800 commits, and the disk was asked only 111 times. The busier it is, the better it gets.

> [!WARNING]
> **Common mistake: saying more than you know**
>
> Look at `end` and `head`. They're remembered *before* the save, and not read again afterwards. While the disk was working, more may have come into the log. Is that saved, too? Nobody knows. With `state.end` instead of `end`, everything works, every test with one thread is green, and now and then you show something that isn't on the disk. The test `written_while_saving` has a disk of its own just for this: it writes something in the middle of each save.

## Clearing under their feet

The log must not grow forever. So now and then, we copy the newest pages into the tree's file, and begin again from the front. But there are readers!

> [!IMPORTANT]
> **Pause and predict**
>
> A reader began at entry 2. Page 5 has a newer version at entry 3. May we copy that one into the tree's file?

In our picture: yes, because the reader finds page 5 in the log. But think of page 7. It's new in entry 4. The reader finds nothing up to entry 2, and looks into the tree's file, and there it must find the *old* page 7. So nothing may be copied that's newer than the oldest reader.

And when may the log begin again? When everything is copied, and when no reader needs an old entry any more.

```rust
{{#include ../../../store/src/pages.rs:clear}}
```

The copying itself is the same when clearing and after a crash. Its first step looks strange: it writes a note into page 0, and waits for the disk only for that.

```rust
{{#include ../../../store/src/pages.rs:copy_pages}}
```

From the first copied page on, the tree's file is a mixture, and only right *together with the log*. If a bit flips in the log later, reading it ends too early, and we'd put old pages over newer ones without noticing. So the file itself says how much of the log it needs. If there's less, that's an error and not a guess.

A reader that never ends stops all of this. Nothing breaks, but the log grows and grows. That's one of the most common problems with databases in real life: somebody has opened a transaction, gone to lunch, and the disk is full. In PostgreSQL, it's the same with old versions in the tables. You'll hear the question in interviews: *"Our database gets bigger and bigger, although we delete things. What do you look for?"*

What about many *short* readers, of which there's always one? If we only waited for a moment without any, it might never come. So for a moment, we stop the writer. New readers then see everything that there is, and they don't disturb us. We only wait for the old ones, at most a tenth of a second. If that isn't enough, we go on and try again later. That isn't free: if there are always readers that need longer, the writer stands still for a tenth of a second again and again. In an extreme case, a reviewer measured 5,500 commits in four seconds instead of 284,000. It's a setting (`patience`), and like most settings, it only moves the problem: a longer log, or a slower writer.

## Pages in memory

Reading from Linux costs a system call for each page. So we keep those that were used lately. But memory is limited, and somebody must go:

```rust
{{#include ../../../store/src/pages.rs:evict}}
```

Whoever was used since the last look gets a second chance. That's the *clock* algorithm. It's nearly as good as "throw out the one that wasn't used for the longest time", and much cheaper, because reading only sets a flag.

The key of this cache isn't the page's number. There can be many versions of page 5 at once! It's the entry in the log, or "the one from the tree's file".

> [!NOTE]
> **What could be different**
>
> - **Several writers.** We have one at a time. PostgreSQL lets many write at once, and only stops them if two want to change the same row. That needs versions of *rows* instead of pages, and somebody who cleans up (`VACUUM`).
> - **Copy on write** (LMDB, redb): since no page is ever written over, a reader only needs the old root. There's no log to clear. But pages that an old reader still needs can't be used again, so there the *file* grows.
> - **Locks.** Readers and writers wait for each other, row by row. Older databases do that, and SQLite without its log does, too.

## Exercises

1. Two readers begin at entries 2 and 4. Up to which entry may we copy? And when the first one ends?
2. Why does a writer need no snapshot of its own, although it also reads?
3. A program begins a view, and for each of a million keys it asks another server that takes a millisecond. What happens to the store meanwhile? What would you do?

<details>
<summary><b>Solutions</b></summary>

1. Up to 2. Afterwards up to 4.
2. There's only one writer, and nobody else changes anything while it's working. It simply sees the newest of everything, also what isn't saved yet.
3. The view is open for 17 minutes. So long, the log can't begin again, and each change makes it longer. Better: read the million keys first, end the view, and then ask. Or take a thousand at a time, if it's fine that they're not all from the same moment.

</details>

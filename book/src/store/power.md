# Pulling the Plug

> **Source:** `store/tests/common/power.rs`, `store/tests/power.rs`, `store/src/log.rs` · **You'll learn:** how to cut the power a million times in three minutes, what really happens after an error while saving, and how to tell a mistake in the program from one in the test.

The last chapter had a table of five orders that must be right. How do you know that they are?

You could pull the plug. People do that, with machines that switch the power off and on, all night long. But you need hardware, each try takes a minute, and if it fails once in a thousand times, you'll never see the same thing again.

> [!IMPORTANT]
> **Pause and predict**
>
> You know the way out from the chapter about the [bad network](../net/loss.md). What would it be here?

## A disk in memory

The store doesn't know files. It only knows this:

```rust
{{#include ../../../store/src/disk.rs:disk}}
```

So a test can give it a disk of its own, one that remembers two things: what a program *sees*, and what's on the disk *for sure*. Each `write_at` changes only the first. `save` makes both the same.

Then the power goes. What's left? All that was saved. And of everything else, **each block of 512 bytes, by itself: perhaps.** If it was written three times since the last save, any of the three versions may be there. The same for the length of the file. And a file whose folder wasn't saved may be gone.

That's much meaner than a real disk. A real one mostly does things in order, and that's the problem: you'd test for years without seeing the one bad case.

On top of it, there's a program that does random things: transactions, several at once, readers, clearing the log. The power goes at a random moment. Then the store is opened again, and sometimes the power goes *during that*, again and again. At the end, it must be there:

- exactly the state after one of the commits, and never a mixture,
- and not an older one than the last that was confirmed, *or that somebody has seen*.

The second half of that is easily forgotten. If a reader was shown something, it may already have been acted on.

```text
1000000 programs from seed 3000000: nothing lost, and nothing by half
```

That took 173 seconds. Each program loses power up to four times while it's working, and more often while it's opening again.

## What it found

My first version passed all 46 tests that I had by then. It didn't survive the first run with the plug.

### An error is reported once

Sometimes the disk says: "I couldn't save that". Our store then refuses to write any more. Somebody starts the program again. It opens the file, reads the log, and everything is there, complete and with right checksums. It saves the log, to be sure. The disk says OK. It copies the pages into the tree's file. The power goes.

And then the log is **empty**, and the tree is half written.

> [!IMPORTANT]
> **Pause and predict**
>
> The second save said OK. How can the log be gone?

Because Linux had nothing to save. After the first error, it marked the pages in its memory as clean. It had told somebody about the problem, and for Linux, that was it. The data was still in memory, so our program could read it. But it wasn't on the disk, and no `fsync` in the world would bring it there. It said OK because there was nothing *new* to write.

That isn't an invention of my test disk. In 2018, people found out that PostgreSQL had relied on "try `fsync` again" for twenty years. It's known as *fsyncgate*. Today, PostgreSQL crashes on purpose after such an error, and recovers from its log.

But recovering from the log is exactly the moment in which we'd fall into the next trap. So we don't just save what we've read. We write it once more:

```rust
{{#include ../../../store/src/log.rs:again}}
```

Now the pages are new for Linux, and saving has something to save. I found the same mistake a second time, at the very first header of a new store, and a third one right next to it: when clearing, I cut off the log first and saved the new header afterwards. If that failed, readers looked for pages that were gone.

### The test was wrong, too

Three times, it wasn't the store. It was my disk, which was stricter than any real one. After a failed save, it forgot the file's *length* forever, even if the same bytes were written again and saved. In another case, it brought back an old shortening of the file, long after newer data behind it had been saved. No disk does that.

That last one came up in 2 of 1,000,000 programs. A hundred thousand had been green.

> [!WARNING]
> **Common mistake: repairing whatever is red**
>
> If a test fails, something is wrong. But what? I could have changed the store until my impossible disk was happy. It would have been more complicated, for nothing. So before you repair, find the exact steps, one after the other, and ask at each one: could that really happen? Each time when the *disk* was wrong, I wrote a test for the disk.

## Every single moment

Random is good for what you haven't thought of. But for the basics, we can do better. A short program in which everything happens once has @@OPS@@ operations. So we cut the power after the first, after the second, and so on, each 200 times with other dice. Then there's no moment that was never tried.

> [!TIP]
> **Try it**
>
> Each of these mistakes is a single line. Which one do you think is found first?
>
> ```bash
> STORE_SEEDS=100000 cargo test --release --test power
> git apply tests/planted/new-header-not-saved.patch       # or folder-not-saved, tree-not-saved, found-and-only-saved
> cargo test --release --test power
> git apply -R tests/planted/new-header-not-saved.patch
> ```

> [!NOTE]
> **What could be different**
>
> - **Look at the real calls.** `strace` shows each `write` and `fdatasync` of a real program. From this list, one can calculate all states that a power cut could leave, and try them. Researchers did that with eleven well-known programs in 2014 and found mistakes in nearly all of them.
> - **A whole simulated world:** disk, network, clock and threads, all from one seed. FoundationDB was built like this from the first day. TigerBeetle does it too, and so does Turso, which you'll meet in [chapter 8](the-real-one.md).
> - **Believe the disk.** Some disks say "saved" and have it only in their own memory, without a battery. Against that, no software helps. Good ones have a capacitor that gives power for the last few milliseconds.

## Exercises

1. Our disk in memory never tears a block of 512 bytes. Where does the store rely on that?
2. After an error while saving, the store still lets everybody read. Is that right? What exactly do they see?
3. `kill -9` in the middle of writing, 200 times: nothing is lost (`tests/kill.rs`). Why does that say nothing about power cuts?

<details>
<summary><b>Solutions</b></summary>

1. At the log's header, with its 32 bytes: it's the old one or the new one. Everything else has a checksum and a second copy. That's also why a damaged header is an error: a power cut can't do that.
2. They see what was saved before the error. What was in the failed save, nobody ever sees: it may be there after the next start, or not, and nobody was told that it's there.
3. If a program dies, Linux doesn't. Whatever was written is in Linux's memory, and gets to the disk some time. So this test would also be green without a single `fdatasync`. (Try it!) It tests something else: that the log can be read at any moment, with real files.

</details>

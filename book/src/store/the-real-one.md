# The Real One: Turso

> **You'll learn:** to find the ideas of this part in a rewrite of the most used database in the world, which of our mistakes are open issues there, where a first contribution could fit, and how to talk about all this in an interview.

SQLite is in every phone, every browser and most cars. It's written in C, its code may be used by everybody, but it doesn't take changes from outside. [Turso](https://github.com/tursodatabase/turso) is a complete rewrite in Rust that uses the same file format, and it does take them.

It's built like ours: a B-tree in pages, a log with whole pages, one writer and many readers. All links go to version **0.8.4** from November 2026. Newer ones will look different.

## Following a commit

1. [`tablebtree_seek`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/btree.rs#L2441) finds the way from the root to a leaf, and [`insert_into_cell`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/btree.rs#L10119) puts the new entry in. Unlike us, it moves bytes around inside of the page.
2. Is the page too full? [`balance`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/btree.rs#L3289) is our `put_or_split` and `merge` in one. [`balance_quick`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/btree.rs#L3414) is the case at the right edge, our `last`.
3. [`append_frames_vectored`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/wal.rs#L4645) puts the changed pages into the log. SQLite calls an entry a *frame*.
4. Then comes the `fsync`, and [what happens if it fails](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/pager.rs#L4723): the program stops, on purpose. You know why.

And for a reader:

5. [`begin_read_tx`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/wal.rs#L3450) remembers how long the log is, and [`find_frame`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/wal.rs#L3621) finds the newest version of a page up to there.
6. [`checkpoint_inner`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/wal.rs#L4926) is our `clear`, and [`restart_log`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/wal.rs#L5329) our `begin_again`.
7. After a crash, [`build_shared_wal`](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/sqlite3_ondisk.rs#L1686) reads the log from the front.

`btree.rs` has 15,474 lines and ours has some 400. Most of the difference is SQL: tables and indexes are different kinds of trees, a cursor must survive changes, and everything must be *exactly* like SQLite, because both read the same files.

## What's the same, and what isn't

| Ours | Turso and SQLite | What's different |
|---|---|---|
| a checksum for each page | none in the tree's file, by default | SQLite believes the disk. A flipped bit is wrong data |
| an entry depends on the salt and its number | on the salt, and on **all entries before it** | they may write over entries in the middle of a round, and we never do |
| a log of its own for each opening | the log stays, and all processes share it | several programs may open the same file, and need shared memory to agree |
| a view blocks clearing | the same | the same problem for everybody |
| `fdatasync` on a thread of its own | asynchronous, often with `io_uring` | the whole of Turso is a state machine that's asked again and again. You know that from Part III |
| a simulated disk | [a simulator](https://github.com/tursodatabase/turso/tree/v0.8.4/testing) for disk, threads and time, and others next to it | the same idea, much further |

## Our mistakes, as their issues

When I looked through Turso's open issues for this page, I had to smile. These were all open on 1 January 2027:

- [**The folder isn't saved**](https://github.com/tursodatabase/turso/issues/12245) after a new database was created, so after a power cut, the file may be gone. That's the line in [chapter 1](saved.md) that surprises everybody.
- [**A failed `fsync` is reported only once**](https://github.com/tursodatabase/turso/issues/12940). One connection gets the error. Another one saves the same file right after that, gets an OK, and builds on something that isn't there. That's [chapter 5](power.md), word for word.
- [**The log's magic number and version aren't checked**](https://github.com/tursodatabase/turso/issues/14340) when reading it.

These people are very good, they have a simulator that runs day and night, and it happens to them, too. That's no reason to feel superior. It's a reason to believe that these things are *hard*, and that you now know something that matters.

## Your first contribution

> [!NOTE]
> **What about AI?**
>
> Turso's [rules](https://github.com/tursodatabase/turso/blob/v0.8.4/CONTRIBUTING.md) welcome tools like the one that wrote this book, and say under which conditions: you understand the code that you submit, you can explain and defend it, you keep it small, and you check that your new test really fails without your change. If you find a bug in a part that you don't know, a clear report is worth more than a generated repair.
>
> That's a good rule for every project, also for those that don't write it down. And look it up each time: others, like smoltcp in [Part IV](../net/the-real-one.md), accept nothing from an AI.

How to begin:

1. **Build it and use it.** (Their source asks for a certain version of Rust, which `rustup` then installs by itself.) `cargo run --package turso_cli --bin tursodb test.db`, and then the same commands in `sqlite3`. Each difference is a bug, and that's why there are always some.
2. **Read the issues about what you know.** Search for `wal`, `fsync` or `checkpoint`. In the last weeks of 2026, several new ones came in every week, many with exact steps. Ask whether somebody is working on it already.
3. **Begin with the test.** Take an issue with steps, and turn them into a test that fails. That's often the larger half, and it's welcome even without the repair.
4. **Look at a small one first.** The label `good first issue` had 16 open ones on that day.

> [!TIP]
> **Try it**
>
> Break it! In [`sqlite3_ondisk.rs`, line 1923](https://github.com/tursodatabase/turso/blob/v0.8.4/core/storage/sqlite3_ondisk.rs#L1923), the log's reader compares the checksum of each entry: `if calc != (c1, c2)`. Make it `if false && calc != (c1, c2)`. And the same with the salts in line 1906. Now it believes any rubbish at the end of a log.
>
> ```bash
> git clone --depth 1 --branch v0.8.4 https://github.com/tursodatabase/turso ~/cloud-build/turso
> cd ~/cloud-build/turso
> cargo test -p turso_core --lib          # some minutes to build, one to run
> ```
>
> Which of the 2,509 tests notices?

When I tried it, **none did**. You know from [chapter 5](power.md) what that means: not that the code is wrong, it's right! But that somebody could break it tomorrow, and nobody would see it. So here's an idea for a first contribution that isn't a repair at all: *a test that opens a database whose log has a damaged entry.* Before you begin, be as careful as you'd want others to be. I only ran the tests of this one library, and not the simulator or the tests in `tests/`. Look whether it's still like that in the newest version, search for somebody who's on it already, and ask.

## Questions that you may hear in an interview

Say your answer out loud before you open it.

<details>
<summary><b>1. What happens between <code>COMMIT</code> and "OK"?</b></summary>

The changed pages, or a description of the changes, go to the end of a log, followed by a commit mark. Then the database waits with `fsync` until the disk has the log. Often several commits share one wait. Only then is it confirmed. The tables themselves are written later, because after a crash, they can be repaired from the log.

</details>

<details>
<summary><b>2. Why is writing to a log faster than writing the pages in place? The data is written twice!</b></summary>

What's slow is waiting, not writing. The log needs one `fsync` for one piece at the end of a file. The pages would be spread over the whole file, and they couldn't be made safe together at all. They're written later, many changes at once.

</details>

<details>
<summary><b>3. Why do databases use B-trees and not binary trees?</b></summary>

A disk reads whole blocks. A page with hundreds of keys divides the data by hundreds with one read, so three or four reads are enough for millions of keys. A binary tree would need over twenty. In addition, neighbours are next to each other, which makes ranges cheap.

</details>

<details>
<summary><b>4. B-tree or LSM tree?</b></summary>

An LSM tree turns random writes into long sequential ones, so it's good for loads with many writes. It pays with reads that may look into several files, and with merging in the background. A B-tree reads predictably and is good for ranges and for many reads. I'd ask for the share of writes, whether the data fits into memory, and what the slowest 1% may cost.

</details>

<details>
<summary><b>5. What does <code>fsync</code> promise, and what doesn't it?</b></summary>

That everything written to this file before is on the disk, if it returns without an error. It doesn't say anything about the folder in which a new file is. And after an error, a second call may succeed although the data is lost, so one must write it again or recover from a log.

</details>

<details>
<summary><b>6. What's snapshot isolation?</b></summary>

Each transaction sees the state of the moment in which it began, whatever others do. Readers never block writers. It's made with several versions of pages or rows. With several writers, something strange is still possible, *write skew*: two read the same things, change different ones, and together break a rule that each of them has checked.

</details>

<details>
<summary><b>7. A database grows and grows, although rows are deleted. What do you look for?</b></summary>

A transaction that has been open for a long time. Its snapshot needs the old versions, so neither the log nor the old rows can be cleaned up. I'd look for the oldest open transaction, and for connections that are "idle in transaction".

</details>

<details>
<summary><b>8. One commit takes half a millisecond. How do you save 20,000 per second?</b></summary>

Group commit: all that come in while the disk is busy share the next wait. Or several changes in one transaction. Or, if losing the last second is fine, don't wait for each one, but say so clearly. What I wouldn't do is switch off `fsync` and hope.

</details>

<details>
<summary><b>9. How do you test that no data is lost in a power cut?</b></summary>

I put a layer between the program and its files, and behind it a simulated disk. At a random moment, each block that wasn't saved arrives or doesn't. Then the store is opened again and must be exactly in the state of one commit, not older than the last confirmed one. With a seed, each failure can be repeated. And I check the test itself by removing an `fsync`.

</details>

<details>
<summary><b>10. What's a torn page, and what helps against it?</b></summary>

A page that was written only partly when the power went, for example 8 blocks of which 5 are new. A checksum recognises it. To repair it, one needs a complete copy somewhere else: in the log, or in a separate area, like the double-write buffer in MySQL.

</details>

## What you've built

The four questions of a systems engineer:

1. **Who owns this?** Linux, as long as the disk hasn't confirmed it. Your program only has a copy, and a hope.
2. **What does it cost?** Count the waits, not the bytes. 4 KiB more cost nothing, one wait more costs half a millisecond.
3. **What if it stops right here?** That's the question of this whole part. Ask it behind each single line that writes.
4. **How would I know?** By pulling the plug a million times. And by asking whether the plug is a real one.

In the next part, we'll build the box in which such a server lives: a container. You'll see that there's no such thing. There's only a process that has been told a different story about the world.

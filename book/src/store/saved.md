# What "Saved" Means

> **Source:** `store/src/simple.rs`, `store/src/disk.rs`, `store/src/crc.rs` · **You'll learn:** where your data really is after a `write`, what a power cut leaves behind, and how to keep a promise in a hundred lines.

You press "pay". The page says "done". A second later, the power goes in the data center. Is your order still there when the light is back?

Somebody has promised that. This part is about how such a promise is kept, and how it's broken by a single missing line. We build a database: keys and values in a file, like the heart of SQLite. It has no SQL, but it keeps its word.

## A write is a wish

```bash
cd store
cargo run --release --example saved -- ~/cloud-build
```

This program writes 4 KiB behind each other, 500 times, in three ways. Here it was a Fedora VM on a Core Ultra 9 185H:

```text
only write     1.7µs    , slowest 1%: 4.5µs
and sync_data  574.0µs  , slowest 1%: 1.7ms
and sync_all   693.5µs  , slowest 1%: 2.1ms
```

> [!IMPORTANT]
> **Pause and predict**
>
> The second one is over 300 times slower. What does the first one *not* do?

It doesn't touch the disk. `write` only copies your bytes into Linux's memory, into the *page cache*. Linux writes them to the disk some time later, usually within half a minute, in any order it likes. That's a wonderful idea: most programs never wait for a disk. And if your *program* crashes, nothing is lost, because Linux has the data.

But if the *power* goes, it's gone. The program had no error. It had a wish.

`fsync` is how you turn the wish into a fact. It waits until the disk says "I have it". Rust calls it `sync_all`. `sync_data` leaves out things that nobody needs, like the time of the last change.

> [!WARNING]
> **Common mistake: a time limit for `fsync`**
>
> Usually half a millisecond. But one of my tests stood still for 30 seconds, and I was sure that I'd built a deadlock. Then I let a five-line Python program do nothing but `fdatasync` next to it. In the same moment, *that one* needed 30 seconds, too. So it wasn't my code.
>
> "The file system is busy", I thought, and I wrote that into this chapter. It was wrong. Hours later, I looked at the disk while everything stood still: **not a single byte was moving.** Nobody was busy. Somebody had lost a message. `journalctl -k` had told it all day long: `nvme0: I/O timeout, completion polled`. The virtual disk of my virtual machine does its work, but sometimes its "I'm done" gets lost. After 30 seconds, Linux looks for itself, and finds that it was done long ago.
>
> Two lessons. `fsync` has no promise about time, so don't put a short limit on it. And "it's probably busy" is a guess. Measure whether it's really doing something.

## What's left after a power cut

Suppose the power goes in the middle of writing 4 KiB. What's in the file?

Disks write in *blocks*, of 512 bytes or more. A block arrives completely or not at all. But our 4 KiB are eight blocks, and each of them arrives or doesn't, by itself. The third one may be there, and the first one not. That's called a *torn write*.

And there's more that may be missing:

- **The order.** You write A and then B. After the cut, B is there and A isn't.
- **The length.** The file's length is information of its own, and can be old while the data is new.
- **The file.** A new file's *name* belongs to its folder. If you've saved the file but not the folder, there may be no file.

The last one surprises nearly everybody. It's why our `open` saves the folder as well.

## A store in a hundred lines

With this, we can build something that's really correct. Each change goes to the end of a file, and then we wait for the disk. Everything is also in memory, so that reading is easy:

```rust
{{#include ../../../store/src/simple.rs:append}}
```

In front of each record is a *checksum*: four bytes that are calculated from all the others. If a single bit is different, they don't match any more.

> [!IMPORTANT]
> **Pause and predict**
>
> Why do we need it? We wait for the disk after each record. So everything is there completely.

Everything that was *confirmed*, yes. But the power may go while the last one is on its way. Then there's half a record at the end, and when we open the file again, we must recognise it:

```rust
{{#include ../../../store/src/simple.rs:open}}
```

We read from the front, as long as the records are right. At the first wrong one, we stop, and cut off the rest. Was something lost? Only what was never confirmed. Nobody has got an "OK" for it.

Look at the end. Why do we write and save what we've only *read*? Because "it's in the file" and "it's on the disk" are two different things. If just the program had crashed before, the last record may only be in Linux's memory. We'd show it to somebody, the power goes, and it never existed.

I have to admit something here. In my first version, it only said `save`, and above it, the word "correct". Saving *is* enough if the program had crashed. But if saving had *failed* before, it does nothing at all, and says OK. You'll meet this trap in [chapter 5](power.md), and I had already found it there, in the large store. I just didn't look back at the small one. A reviewer did, and a test needed 107 tries to lose a confirmed change. If you find a mistake, ask at once: *where else have I made it?*

And look at `broken` in the first piece of code. If `save` fails, we don't try again, for the same reason.

(`save` is `sync_data`. Our store only talks to files through a small interface in `disk.rs`. In chapter 5, that pays off.)

## So what's missing?

It's correct, it's short, and for some programs it's all they need. But:

- **It reads its whole history at each start.** With 200,000 records, that took 0.14 seconds here. With a hundred times as many, it would be 14.
- **The file only ever grows.** Change one key a million times, and you have a million records.
- **Everything must fit into memory.**
- **One change, one wait.** No way to change two things together, or none of them.

The rest of this part is about these four points.

> [!NOTE]
> **What could be different**
>
> - **Clean up now and then:** write a new file with only the newest values, and then replace the old one. Redis does that with its append-only file, and a store called Bitcask did, too. Then you only have to fit the *keys* into memory.
> - **Don't wait for each record.** Wait once per second, and lose at most a second. Redis does that if you switch on its append-only file and say nothing else. (Without that file, it only writes everything down now and then, and a power cut may cost minutes.) That's fine if everybody knows it.
> - **Leave out Linux's memory** with `O_DIRECT`. Large databases do that, because they know better what to keep. But even then, you need `fsync` for the disk's own memory.

## Exercises

1. You save a file in an editor with "write a new file, then rename it over the old one". What must be saved, and in which order, so that after a power cut there's always one complete version?
2. In `simple.rs`, leave out the check of the checksum (`record` always returns something). Which test notices first? Try it.
3. The CRC finds each single flipped bit. Does it also find somebody who changes your file on purpose?

<details>
<summary><b>Solutions</b></summary>

1. Write the new file, save it, rename it, save the folder. If you rename before saving, the new name may point to an empty file after the cut. That has happened to many people with many programs.
2. `a_wrong_byte_ends_it` and, if the lengths are wrong by then, `cut_off_at_every_length`.
3. No. Whoever changes the data can calculate the new checksum, too. It's made for accidents. Against people, you need a secret key.

</details>

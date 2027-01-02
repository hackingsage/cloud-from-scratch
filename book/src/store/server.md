# A Real Server

> **Source:** `store/src/bin/stored.rs`, `store/src/resp.rs`, `store/bench/` · **You'll learn:** how a database talks, how one wait becomes enough for fifty clients, and how we compare with SQLite, redb and Valkey.

Until now, our store is a library. Now it becomes a server, and it speaks a language that many programs know already: Redis's.

```bash
cargo run --release --bin stored -- ~/cloud-build/shop.db &
redis-cli -p 7000
```

```text
127.0.0.1:7000> SET balance:arul 500
OK
127.0.0.1:7000> INCR visits
(integer) 1
127.0.0.1:7000> GET balance:arul
"500"
```

Now `kill -9` the server, start it again, and ask once more. It's all there.

## The language

A request is a list of byte strings, and each one says how long it is:

```text
*2\r\n$3\r\nGET\r\n$12\r\nbalance:arul\r\n
```

> [!IMPORTANT]
> **Pause and predict**
>
> Somebody sends `*1\r\n$1099511627776\r\n`, and then nothing. What does a careless server do?

It takes a terabyte of memory, to be ready for the rest. That one line is the whole attack. So we never take memory for what's only *announced*. We look whether it's allowed, and then wait until the bytes are really there:

```rust
{{#include ../../../store/src/resp.rs:parse}}
```

A test sends such lines from fifty connections at once. Others don't notice.

## One writes for all

Fifty clients, each wants to save something. And only one may write at a time. That sounds like fifty times waiting for the disk.

```rust
{{#include ../../../store/src/bin/stored.rs:writer}}
```

All writing goes through a single task. It takes *everything* that's waiting, puts each request into the log as a transaction of its own, and then waits once. While the disk is busy, new requests arrive, and they're the next group.

It's the same idea as in the last chapter, but without fifty threads that wake each other. And nobody gets an answer before the disk has it. The waiting itself happens in `unblock`, which you know from Part III. An `fdatasync` on a worker thread would stop all other tasks there.

> [!WARNING]
> **Common mistake: the answer comes first**
>
> One could send OK right after the change is in the log. It would be ten times faster, and nobody would notice. Until the power goes. I planted that mistake, and `kill -9` doesn't find it: Linux still has the data. It's found by something else. Right after `SET`, the same client asks with `GET`, and gets nothing, because readers only see what's saved.

## Several things at once

`MULTI` and `EXEC` put several commands into one transaction:

```text
127.0.0.1:7000> MULTI
OK
127.0.0.1:7000(TX)> INCR x
QUEUED
127.0.0.1:7000(TX)> INCR y
QUEUED
127.0.0.1:7000(TX)> EXEC
1) (integer) 1
2) (integer) 1
```

For us, that's nearly nothing: all commands go to the writer together, and it uses the same transaction for them. A test lets one client count two numbers up like this, and another one look at both. They're always the same.

`SCAN` is more interesting. It walks through all keys in small steps, and between them, the client only remembers a *number*. In Redis, this number is a place in its hash table. We have a tree, and a place in there is a key. So the server remembers the last key for each number. Since our keys are sorted, we can promise something that Redis can't: each key that's there the whole time comes exactly once.

## Next to the others

Five rounds in random order, medians, in a Fedora VM on a Core Ultra 9 185H. 200,000 keys of 16 bytes, values of 100. All of them wait for the disk at each commit. The files are in a folder in which btrfs doesn't copy on write (`chattr +C`), as it recommends for databases. Otherwise, all of them are slower. Per second:

| | Ours | SQLite | redb | `simple.rs` |
|---|---|---|---|---|
| Save one change, 1 thread | 2,120 | 1,980 | 1,730 | **2,480** |
| Save one change, 16 threads | **7,670** | 1,840 | 1,630 | 2,340 |
| Load in order, 1,000 per commit | 503,000 | 601,000 | **671,000** | - |
| Load at random, 1,000 per commit | 43,800 | 42,000 | **73,800** | - |
| Read at random, 1 thread | 1,430,000 | 1,180,000 | **1,990,000** | - |
| Read at random, 4 threads | 1,150,000 | 3,580,000 | **6,840,000** | - |
| The same next to a writer | 1,010,000 | 1,610,000 | **6,070,000** | - |
| and the writer next to them | **1,830** | 1,320 | 1,380 | - |
| Walk through everything | **15,000,000** | 9,830,000 | 14,500,000 | - |
| Size in MiB, loaded in order | **25.6** | 30.0 | 34.0 | - |
| Size in MiB, loaded at random | 42.9 | **34.7** | 68.0 | - |
| Open after a crash, milliseconds | 18.0 | **3.6** | 33.1 | 142 |

With one thread, all of them save about 2,000 changes per second. That isn't the speed of the programs, it's the speed of the disk.

> [!IMPORTANT]
> **Pause and predict**
>
> With 16 threads, ours is four times as fast as SQLite and redb. Why doesn't it help *them* that there are more threads?

They have one writer at a time, as we do. But theirs keeps the lock while it waits for the disk. Ours gives it back before, and the next ones come into the log in the meantime. That's the group commit from [the last chapter](readers.md), and it's the only place where we clearly win.

The price is somewhere else. Look at reading with four threads: redb gets more than three times as fast, and ours gets *slower* than with one. For each single page, we take the same few locks: for the log, for the state, and for the cache. Four threads mostly stand in line there. It's marked as a `shortcut` in `pages.rs`, and it's the first thing that I'd change for a real program.

And after loading at random, our file has 43 MiB instead of 26. Pages that were split are half empty, and the log is still there as well.

And the server, next to Valkey with `appendfsync always`, asked by `valkey-benchmark`:

| | Ours | Valkey |
|---|---|---|
| `SET`, 1 client | 1,660 | **1,900** |
| `GET`, 1 client | 16,300 | **21,500** |
| `SET`, 50 clients | 16,500 | **35,900** |
| `GET`, 50 clients | 137,000 | **142,000** |
| `SET`, 50 clients, 16 commands at once | 27,200 | **382,000** |
| `GET`, 50 clients, 16 commands at once | 841,000 | **1,420,000** |

When reading, we're close behind. With one change at a time, too. But with 16 commands at once, Valkey is **14 times as fast**, and no clever trick would help us there.

Valkey writes down what was asked: some 150 bytes for each `SET`. We write a whole page of 4,096 bytes, because one entry in it has changed, and some time later the same page once more into the tree's file. At 27,000 per second, that's over 100 MB each second, only for the log. This is called *write amplification*, and it's the price of logging pages instead of changes. In return, Valkey must keep everything in memory, and reads its whole history when it starts.

> [!WARNING]
> **Common mistake: believing a good number**
>
> My first table said that SQLite saves *ten million* changes per second with 16 threads. I was about to write it down. But the disk only manages 2,000 waits per second, so it couldn't be true. I had made two mistakes in the measurement. It took out the pauses of my broken virtual disk, and took out much too much. And one test wrote the same value again and again, and SQLite is clever enough not to save anything then.
>
> Before you measure, write down what's *possible*. Here it's one division: one second by the time of one wait. Whatever lies far above is a discovery or a mistake, and it's nearly always a mistake.

> [!NOTE]
> **What could be different**
>
> - **Everything in memory, and only a log on the disk.** That's Redis and Valkey. Reading never touches a disk, and there's no tree to write. But all data must fit into memory.
> - **No server at all.** SQLite is a library, and your program reads the file itself. No network, no waiting for another process. For many websites, that's all they need.
> - **Save on several machines** instead of one disk. If two others have it in their memory, it survives the loss of one machine, and it's faster than `fsync`. That's the beginning of distributed systems, and of their problems.

## Exercises

1. With one client, `SET` can't be faster than one `fdatasync`. With fifty clients, it's many times faster. Where's the limit then?
2. Use `strace -f -c -e trace=fdatasync` on the server while `valkey-benchmark -p 7000 -t set -n 10000` is running. How many commits share a wait?
3. A client sends `SET a 1`, `GET a` and `SET b 2` in one piece, without waiting for answers. How often does the server wait for the disk?

<details>
<summary><b>Solutions</b></summary>

1. In the size of the group: with fifty clients, at most fifty changes can wait for the same save. With more clients, or with several commands at once (`-P 16`), it gets faster still, until the processor is busy.
2. Divide 10,000 by the number of calls. Here it was 435 calls with 50 clients, so 23 each. That's about half of the clients, because there are always two groups: one waits for the disk, and the other one has just got its answers and sends the next request.
3. Twice. The first `SET` must be done before `GET`, because a client always sees its own changes. Two `SET`s right behind each other would share a wait.

</details>

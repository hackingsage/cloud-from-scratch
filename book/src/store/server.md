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

@@TABLE1@@

@@TEXT1@@

And the server, next to Valkey with `appendfsync always`, asked by `valkey-benchmark`:

@@TABLE2@@

@@TEXT2@@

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

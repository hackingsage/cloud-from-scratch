# Project 5, the storage engine: design

Status: approved by Arul on 2027-01-01, with approach A.

Part of [A Cloud From Scratch](2026-12-26-cloud-from-scratch-design.md). Its rules for the repo, the book, dependencies and measurements apply here too.

## What and why

`store` is a Rust library that keeps keys and values in a file, and a small server that speaks Redis's language. Its promise: **what was confirmed is still there after a power cut, and nothing is ever half done.** Every backend depends on that promise, and few
people can say how a database keeps it, or how it's broken by one missing line. Logs, recovery and B-trees are also classics in interviews.

**Decided by Arul:** a storage engine in Rust with a B+tree, a write-ahead log and transactions, one writer at a time with readers on snapshots, keys and values without SQL, `redis-cli` through a small server on `runtime/`, and approach A below. The rest is Claude's proposal.

### Goals

- A confirmed change survives a crash at any moment, and a transaction is there completely or not at all.
- Readers never wait for the writer, and never see half of a transaction. Each one sees the state from the moment it began.
- `redis-cli` works with it, for the commands below.
- It opens quickly after a crash, and the log doesn't grow forever.

### Non-goals

- SQL, types, several tables, replication, encryption, compression, expiring keys, Redis's lists and hashes.
- Several writers at once, or several processes with the same file. A second process gets an error.
- Protection against a disk that lies about having saved something. The book says what that means.
- Repairing a damaged file. It's detected and reported.

### What would make it a failure

- One confirmed change that's gone, or one byte that's wrong.
- A transaction that's there by half, after a crash or for a reader.
- A damaged file that makes it panic, or return wrong data without an error. (One exception that SQLite has, too: if the *log* is damaged later, that looks like a power cut, and the store opens in the state of an earlier commit.)
- An error while saving that's ignored, or tried again as if nothing had happened.

## Approaches

| | Trade-off | |
|---|---|---|
| A. B+tree with a write-ahead log (SQLite) | One wait for the disk per commit, and several commits can share it. Readers use old versions in the log. Needs recovery, and regular clearing of the log | **Picked by Arul** |
| B. B+tree that never overwrites a page (LMDB, redb) | Less code, and nearly no recovery. But each small change writes the whole path up to the root, and there's no log to learn from | |
| C. Log-structured merge tree (RocksDB) | Fastest for many writes. But much of the work is merging files, and reading gets more complicated | |

Within A, the log holds **whole pages**, as SQLite's does, and not descriptions of changes, as PostgreSQL's mostly does. Recovery is then a simple copy that may be repeated any number of times. The price is more bytes per change. The book explains both.

## What it looks like

```text
$ cargo run --release --bin stored -- ~/cloud-build/shop.db &
$ redis-cli -p 7000 SET balance:arul 500
OK                                         # from here on, it survives a power cut
$ kill -9 %1                               # start it again, and ask:
$ redis-cli -p 7000 GET balance:arul
"500"
```

In a program:

```rust
let store = store::Store::open("shop.db")?;
let mut tx = store.write()?;              // waits until no other writer is active
tx.set(b"balance:arul", b"400")?;
tx.set(b"balance:mira", b"100")?;
tx.commit()?;                             // both or none, and on the disk when it returns

let view = store.read()?;                 // from now on, always the same state
view.get(b"balance:arul")?;
for entry in view.range(b"balance:".as_slice()..)? { /* in the order of the keys */ }
```

A write transaction that's dropped without `commit` never happened.

## How it works

```mermaid
flowchart LR
    W["one writer"] -->|changed pages| L["log: shop.db-log"]
    L -->|clearing| F["tree: shop.db"]
    R["readers"] -->|newest version that they may see| L
    R -->|all other pages| F
```

- **Pages:** the file consists of pages of 4 KiB. Each has a checksum, so damage is an error and never wrong data. The first page says where the root is and which pages are free.
- **The tree:** a B+tree with keys and values of any length, sorted by bytes. Full pages are split, and nearly empty ones are merged. Values that don't fit go into pages of their own. Limits: keys up to 1 KiB, values up to 16 MiB.
- **Commit:** the changed pages are appended to the log, each with a checksum (corrected while building: it covers the entry's number and a random number of this round of the log, and not all entries before it, because that protects from nothing here). The last one says "commit". Then we wait until the disk has it (`fdatasync`), and only then is it confirmed.
- **Group commit:** while one commit waits for the disk, the next transaction may already work. One wait then confirms all that are in the log by now. Readers only see what's on the disk. Otherwise, somebody could see a change that a power cut then takes back.
- **Readers:** a reader remembers how long the log was when it began. For each page, it takes the newest version before that point, or the one from the file.
- **Clearing the log** (*checkpoint*): the newest pages are copied into the tree's file, the disk confirms them, and only then may the log begin again from the front. Never further than the oldest reader allows. So a reader that never ends lets the log grow. That's a limit on purpose, as in SQLite, and the library can say how long the log is. But many short readers that overlap must not hold it up: once everything is copied, new ones read only the file, and the old ones run out.
- **After a crash:** read the log from the front, stop at the first wrong checksum, and forget everything behind the last "commit". A log that has begun again has a new random number in its header, so leftovers from before can't be mistaken for new pages. What's found must be confirmed by the disk before anybody sees it: after a mere program crash, it may only be in Linux's memory.
- **If saving fails,** also because the disk is full: the store accepts no more writes until it's opened again, and every waiting commit gets the error. Reading still works. Calling `fsync` again could report success although the data is gone. PostgreSQL learned that in 2018.
- **The small things that lose data:** a new file's *directory* must be saved too, and a lock on the file keeps other processes out.

The library waits for the disk in the normal, blocking way. The server runs on `runtime/` and hands that work to its threads for blocking work (`unblock`).

**The server** knows `PING`, `GET`, `SET`, `DEL`, `EXISTS`, `INCR`, `DBSIZE`, `SCAN`, and `MULTI`, `EXEC`, `DISCARD` for several commands in one transaction. `SCAN` gives out numbers as positions, so the server remembers the key for each, a limited number per connection. Every other command gets a clear error, and the questions that `redis-cli` asks when it starts get an answer. It only listens on this
machine (127.0.0.1), because it has no password. Lengths in requests are checked before memory is used for them.

Dependencies: `libc`, and `runtime` for the server. SQLite and `redb` only for measuring.

The book gets there in steps, as before. First comes a store of about a hundred lines that appends each change to a file, and keeps everything in memory. It's correct, it stays in the repo, and measuring it shows what's missing: it reads its whole history at each start, and never gives back space.

## Tests

- **A disk in memory that loses power.** The engine reaches files only through a small interface: read, write, change the length, save. A simulated disk remembers what was saved for sure. At a power cut, each block of 512 bytes that wasn't saved arrives or doesn't, in any combination, and so does a new length of the file. Random programs run on it, the power
  goes at a random moment, also during recovery itself, and the store is opened again. Then it must hold exactly the state after one of the commits: the last confirmed one, or a later one that had begun to save. Seeds repeat each run.
- **Errors instead of power cuts:** the same disk can report "no space" or "saving failed" at any moment.
- **Next to a simple model:** millions of random operations on the store and on Rust's `BTreeMap`, with the same answers. After each run, a checker walks through the whole tree: order, fill, and every page used exactly once.
- **Readers next to the writer:** threads that move money between accounts while others add it all up. The sum never changes.
- **Strange files:** random damage in both files. An error, or the right answer (for the log: of one of the commits), but no panic and never wrong data.
- **Real programs:** `redis-cli`, and `kill -9` in the middle of writing, hundreds of times. A killed program isn't a power cut, since Linux still saves its data. So this tests the real files, and the simulated disk tests the power cuts. The book says so clearly.
- **Planted mistakes**, each caught by the test that's meant for it: for example a missing `fdatasync`, a log that begins again too early, a commit that readers see before it's on the disk, or a checksum that isn't compared.

**Measured**, in the VM: saving one change at a time and with many clients at once, loading many keys, reading, and walking through a range. Next to SQLite (with the same promise: log mode, `synchronous=FULL`), `redb`, the simple store, and for the server Valkey with `appendfsync always`. Also how long opening takes after a crash.
On 2027-01-01, a write of 4 KiB into the VM's `/home` took 8 microseconds, and about 530 with `fdatasync` (median of 300). So one client alone can't save more than some 1,900 changes per second, whatever the code does.

## Chapters

1. What "Saved" Means: Linux's memory, `fsync`, torn writes, and a store in a hundred lines
2. A Tree of Pages: finding a key among millions by reading three or four pages
3. Splitting and Merging: full pages, empty pages, and a checker for the whole tree
4. First the Log: commit, checksums, and what's left after a crash
5. Pulling the Plug: a disk that loses power a million times, and errors while saving
6. Readers Next to a Writer: snapshots, and clearing the log under their feet
7. A Real Server: `redis-cli`, one wait for many commits, and next to SQLite, redb and Valkey
8. The Real One: Turso, a first contribution, and interview questions

**The Real One is [Turso](https://github.com/tursodatabase/turso)**, SQLite rewritten in Rust. In `core/storage`, it has the same parts as ours: `btree.rs`, `pager.rs` and `wal.rs`. It had 16 open issues with the label `good first issue` on 2027-01-01. Its rules allow help from an AI,
if the person understands the change, can defend it, and keeps it small. The chapter says so, and also shows where to look in SQLite's `wal.c`, which doesn't take changes from outside.

## Done when

- Everything above works, and all tests pass in the VM and on GitHub's Ubuntu 24.04.
- A million simulated power cuts without a lost or half change.
- The eight chapters are written, their commands and exercises were tried, and the links check out.
- The numbers come from this laptop, next to SQLite's, redb's and Valkey's, also where ours is slower.
- An independent review is done, and its important findings are fixed.

## Needed from Arul

Approval of this design, a running Fedora VM, and a yes before it's pushed. `redis-cli`, Valkey and SQLite are installed already.

## Left to the builder

File layout, the exact format of pages and log, the size of the page cache (fixed, with a setting), when the log is cleared, how full a page must be, and the exact names of functions.

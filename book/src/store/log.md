# First the Log

> **Source:** `store/src/log.rs`, `store/src/pages.rs`, `store/src/store.rs` · **You'll learn:** how several changes happen all together or not at all, in which order things must reach the disk, and what a database does when it wakes up after a crash.

Mira sends Arul 100. So there are two changes: Mira has 100 less, and Arul has 100 more. They're in two different pages.

> [!IMPORTANT]
> **Pause and predict**
>
> We write both pages and then save. The power goes in between. What may be in the file?

Everything: both, none, only Mira's, only Arul's, and half a page of each. Money appears or disappears. And a split is worse: if only the new page arrives but not the one above, half of the keys can't be found any more.

We can't write two pages at once. No disk can. So we need a trick.

## The trick

**Write down what you're going to do, before you do it.** Somewhere else, at the end of a second file: the *log*.

1. Write the new pages into the log, and at the end a mark: "that was all" (*commit*).
2. Save the log.
3. Only now it has really happened. Say "OK".
4. Some time later, copy the pages to their places in the tree's file.

```mermaid
sequenceDiagram
    participant P as Program
    participant L as Log
    participant D as Disk
    participant T as Tree's file
    P->>L: changed pages, and the mark
    L->>D: save
    D-->>P: I have it
    Note over P: now it has happened: "OK"
    L->>T: some time later: copy
    T->>D: save
    Note over L: only now may the log begin again
```

If the power goes during 1 or 2, there's no mark, or something before it is broken. Then it never happened, and the tree's file was never touched. If it goes during 4, the tree's file may be a mess. But the log has everything, and we simply copy it again.

That's *write-ahead logging*, and it's in nearly every database. The moment in which the transaction happens is a single thing: the mark reaches the disk. Before, it's nothing, and after that, it's everything.

```rust
{{#include ../../../store/src/store.rs:append}}
```

An entry of the log is a page with a small header. The checksum makes sure that it's complete:

```rust
{{#include ../../../store/src/log.rs:entry}}
```

## Waking up

After a crash, we read the log from the front:

```rust
{{#include ../../../store/src/log.rs:recover}}
```

As long as the entries are right, we go on. Pages without a mark behind them stay in `open`, and are forgotten. The rest is copied into the tree's file.

Do we have to know where we stopped last time? No. Copying a page twice gives the same page. That's the beauty of logging whole pages: you can recover as often as you like, and the power may even go *while recovering*. Then the next one begins from the front again.

## The order of things

The whole chapter is really about one table. Each line says what must be *on the disk* before the next thing may happen:

| | First | Then |
|---|---|---|
| A new store | the folder, and the log's header | the first entry |
| Commit | the log | "OK", and readers may see it |
| Clearing the log | a note in the tree's file: "I need the log up to here" | the first copied page |
| | all copied pages | the log may begin again |
| The log begins again | its new header | the first new entry |
| Opening | the log, written once more | showing it to anybody |

Swap any of them, and the store works perfectly, for years, until the day on which the power goes at the wrong moment.

The last but one is the nastiest. The log can't grow forever, so when everything is in the tree's file, it begins again from the front and writes over the old entries.

> [!IMPORTANT]
> **Pause and predict**
>
> The log has ten old entries, all of them long copied. Now it begins again, and entries 1 to 3 are written over. The power goes, and only the new entry 2 has arrived. What does the next one find, if it doesn't know better?

Entry 1 is old, and perfectly right. Entry 2 is broken or from another time. So: one good transaction, and then nothing. It copies the old entry 1 into the tree's file, *over a page that's ten versions newer*. And the rest of the tree doesn't fit to it any more.

That's why there's a random number in the log's header, the *salt*, and in each entry, too. When the log begins again, it gets another one. Entries with the old number aren't valid any more. But this only works if the new header is on the disk **before** the first new entry is written. So there's an extra `save` just for these 32 bytes.

> [!WARNING]
> **Common mistake: a test that can't catch its own mistake**
>
> I had a test for exactly this. I took out the `save` of the header to see the test fail, and it was green. It wrote only *one* new entry, and then either that one is there or the old ones are all there, and both are fine. It needs several new entries of which the first is missing. I'd never have noticed if I hadn't broken it on purpose.

## Two files, one store

What if somebody copies `shop.db` to another machine and forgets `shop.db-log`?

If the store was closed for long, perhaps nothing happens. But think of step 4: the power went while the pages were being copied. Then the tree's file is a mixture. Mira's page is new, Arul's is old, each has a right checksum, and only the log knows that something is missing. Without it, **nobody can see that half a transfer is gone.** In my plan, I had written that the tree's file alone is "a valid, perhaps older, state". The first person who read it critically needed twenty lines to show that it isn't.

So our store refuses to open a tree without its log. SQLite opens it, and its page [How To Corrupt An SQLite Database File](https://www.sqlite.org/howtocorrupt.html) lists exactly this: "Copying a database file without also copying its journal".

> [!NOTE]
> **What could be different**
>
> - **Don't log pages, log changes.** "In page 17, entry 5 is now 400." PostgreSQL mostly does that. It's much smaller. But then copying twice is dangerous, and each page must remember which changes it has seen. And a torn page can't be repaired with a small change, so after each checkpoint, PostgreSQL logs the whole page once anyway.
> - **Never write over anything.** LMDB and redb write a changed page to a new place. Then the page above has changed, because it has a new child, and so on up to the root. At the end, one single write switches to the new root. There's no log and nearly no recovery. But each small change writes the whole way from the leaf to the root.
> - **The other way round:** first save the *old* page somewhere, then change it in place. After a crash, put the old ones back. That's a *rollback journal*, and SQLite does it by default to this day.

## Exercises

1. A transaction changes a value of 5 bytes. How many bytes go into the log, at least? What would it be with a log of changes?
2. Why does a transaction that has only read things not write anything when it commits? Where in the code is that?
3. We save the log for each commit, but not the tree's file. Why is that much cheaper than it sounds, even if the disk has to write everything twice?

<details>
<summary><b>Solutions</b></summary>

1. One page and its header: 4,120 bytes. If it changes the number of keys, page 0 comes along. A log of changes would need perhaps 50 bytes.
2. In `append` in `store.rs`: `changed` is empty, and the head is the same as before. `dropped_never_happened` checks that the disk isn't even touched.
3. We wait for one save of one piece at the end of a file. The pages in the tree's file are spread all over it. They're written much later, all together, and a page that was changed a hundred times is copied only once.

</details>

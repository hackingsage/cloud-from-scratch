# A Tree of Pages

> **Source:** `store/src/page.rs`, `store/src/node.rs`, `store/src/tree.rs` · **You'll learn:** how to find one key among millions by reading three or four pages, and why nearly every database does it this way.

Our data is in a file, and it's larger than memory. Somebody asks for one key. Where is it?

Reading the whole file is out of the question. If the keys were sorted, we could jump into the middle, and halve again and again. For a million keys, that's 20 steps. Each one is a read from a different place on the disk.

> [!IMPORTANT]
> **Pause and predict**
>
> A disk never gives you one byte. It gives you a whole block, and reading 16 bytes takes as long as reading 4,096. How could you use the other 4,080?

Ask more than one question per step! A page with 4 KiB has room for some 200 keys. So instead of "left or right?", we ask "which of 200 parts?". After one step, there's only a 200th left. After two, a 40,000th. After three, one of eight million. That's a **B-tree**, and it's from 1970. It's in PostgreSQL, MySQL, SQLite, and most file systems.

## Pages

```text
page 0: where's the root?
           │
         branch:  ... | key 300 | key 700 | ...        "300 to 700 are in page 17"
                            │
         leaf (page 17):  key 300 = "...", key 301 = "...", ...
```

There are two kinds. **Branches** only show the way: keys, and the page for everything between two of them. **Leaves** have the keys and values themselves. (That's a B*+*tree. In the original, the branches had values, too. Without them, more keys fit, and the tree stays flatter.)

Finding a key then takes a few lines:

```rust
{{#include ../../../store/src/tree.rs:get}}
```

In the tests, a tree with 100,000 keys has three levels, and each search reads exactly three pages. The root is always in memory, and mostly the level below, too. So it's often a single read from the disk.

Inside of a page, the entries lie in any order. Only a list of their places is sorted, two bytes each. So a key of 5 bytes and one of 500 are found in the same way:

```rust
{{#include ../../../store/src/node.rs:find}}
```

## Trust nothing

A page comes from a disk. Disks make mistakes, cables do, and sometimes a page is written to the wrong place. So each page carries a checksum:

```rust
{{#include ../../../store/src/page.rs:seal}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Why is the page's own *number* part of it? It isn't even stored in the page.

Imagine that page 7 was written to the place of page 9. It's a perfect page, and its checksum is right. Only it's the wrong one. With the number in the calculation, it doesn't match at place 9.

And even a right checksum doesn't mean that the content makes sense. Somebody could have made the file by hand. So whoever reads an entry checks each length before using it:

```rust
{{#include ../../../store/src/node.rs:cell}}
```

`tests/strange.rs` puts random numbers into the pages and gives them right checksums, tens of thousands of times. It may get errors, but never a panic, and never an endless loop. While writing it, I read my own code as somebody who wants to do harm, and found three holes: a number of keys that runs below zero, a split that fails with entries larger than ours, and a log of 4 KB that asks for page four billion, which would have made a file of 16 TiB.

> [!WARNING]
> **Common mistake: "that's our own file, we wrote it ourselves"**
>
> You wrote it, on another day, with another version, on a disk that's three years older now. Or a friend sent it to you. SQLite's developers treat each database file like a message from a stranger, because many programs open files that people have downloaded.

## Values that are too long

At least three entries must fit into a page, or the tree can't branch. So if a value is longer than about 1,000 bytes, it gets pages of its own: a chain, in which each page knows the next. In the leaf, there's only its length and the number of the first page.

## Walking through a range

"All orders from March" means: find the first key, and then go on until the last. In many B+trees, each leaf knows its right neighbour for that. Ours doesn't. The range remembers the way from the root down to where it is, and goes up and down again:

```rust
{{#include ../../../store/src/tree.rs:step}}
```

Why not the simple arrow to the right? You'll see in [chapter 6](readers.md): a reader looks at an old version of the tree, while somebody else builds a new one. An arrow in an old page would lead into the new tree.

> [!NOTE]
> **What could be different**
>
> - **Not a tree at all.** An *LSM tree* (RocksDB, LevelDB, Cassandra) collects changes in memory, and writes them as sorted files that never change again. In the background, it merges small files into larger ones. Writing is very fast, because it's always one long piece. But reading may have to look into several files, and everything is written many times while merging.
> - **A hash table.** It finds one key even faster. But "everything from March" is impossible, because neighbours aren't neighbours in there.
> - **Larger pages.** PostgreSQL uses 8 KiB, MySQL 16. Flatter trees, but more to write for each small change.

## Exercises

1. Keys of 16 bytes, values of 100. About how many entries fit into a leaf, and how many into a branch? How deep is the tree with a hundred million keys?
2. Why do branches not need the complete keys? Look for `truncate` in `tree.rs`.
3. Somebody makes a page whose only child is the page itself. What does `get` do?

<details>
<summary><b>Solutions</b></summary>

1. A leaf entry needs 6 bytes for lengths, 2 for its place and 116 for the data, so 4,080 / 124 = 32. A branch entry needs 6 + 2 + 16 = 24, so 170. When pages are about two thirds full: 21 and 113. 100 million / 21 = 4.8 million leaves, / 113 = 42,000, / 113 = 375, / 113 = 4, and one root. So five levels, and the upper three have fewer than 400 pages, which are always in memory.
2. They only have to tell two children apart. Between "apple" and "banana", "b" is enough. Shorter keys mean more per page.
3. After 32 steps, it says that the page is damaged. No real tree is that deep.

</details>

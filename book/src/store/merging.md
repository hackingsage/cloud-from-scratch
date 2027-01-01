# Splitting and Merging

> **Source:** `store/src/tree.rs`, `store/src/store.rs`, `store/src/check.rs` · **You'll learn:** what happens when a page is full, what happens when it's empty, and how to test something that has a million ways to be wrong.

Finding was the easy half. Now a page is full, and another key wants to get in.

## Full

We cut it in two. The right half moves into a new page, and the page above gets to know: "from this key on, go there".

```rust
{{#include ../../../store/src/tree.rs:split}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> And what if the page above is full, too?

Then that one is cut as well, and so on upwards. At the end, it may hit the root. Then there's a new root above it with two children. That's how the tree grows: **at the top, not at the bottom.** So all leaves are always equally deep, without anybody having to care about it.

```rust
{{#include ../../../store/src/tree.rs:set}}
```

Look at `last`. If you load a million keys in order, each new one comes at the far right. A page cut in the middle would leave a left half that nobody ever adds to. You'd have a file full of half-empty pages. So at the right edge, we leave the left page full. A test measures it: over 90% of the space is used. SQLite does the same, and calls it *quick balance*.

## Nearly empty

Deleting is the part that many leave out, and it's allowed: the tree stays correct with half-empty pages. But if somebody deletes 99 of 100 orders, the rest should not be spread over a hundred pages.

If a page is less than a quarter full, we look at its neighbours. If both fit into one page, they move together:

```rust
{{#include ../../../store/src/tree.rs:merge}}
```

Here's the place where most people stumble, and I planted it as a mistake. When two *branches* move together, there's a child without a key: the first one of the right page. In the page above, its key was the one *between* the two pages. That one has to come down. Without it, a whole branch of the tree is gone, without any error.

> [!WARNING]
> **Common mistake: merging at half**
>
> Why not as soon as a page is less than half full? Imagine a page that was just cut in two halves. Somebody deletes one key: merge! Somebody adds one: split! And so on, two pages written for each single change. Between splitting and merging, there must be some distance.

## Where do empty pages go?

They form a chain. Page 0 knows the first free page, and each one knows the next:

```rust
{{#include ../../../store/src/store.rs:free}}
```

No list that has to be stored somewhere, and could get too long: the free pages themselves are the list. (You know that from Part I. The allocator does the same with free blocks.)

The file never gets shorter. Who cuts off the end would first have to move all pages away from there. SQLite has a command of its own for that, `VACUUM`.

## How do you test this?

There are so many cases. Left neighbour, right neighbour, the last key of a page, the root with one child, a key that's longer than all others. I couldn't name them all, so I let two things do it.

The first is **a simple model**. Rust's `BTreeMap` can do the same as our tree, and it's right for sure. So we do a million random things with both, and compare each answer. It first adds more and more, then removes more and more, so that all the splitting and merging really happens.

The second is **a checker** that walks through the whole tree and knows what must be true:

```rust
{{#include ../../../store/src/check.rs:walk}}
```

And for the whole store: each page is used exactly once. In the tree, in a long value, or as a free page. If a page is used twice, two things will overwrite each other some day. If it's used never, it's lost space.

> [!IMPORTANT]
> **Pause and predict**
>
> Why isn't the comparison with `BTreeMap` enough?

Because a wrong tree can give right answers for a long time. A key in the wrong leaf is simply not found, and you only notice if you ask for exactly that one. A page that's used twice is fine until the next change. The checker finds the mistake where it was made, and not a hundred thousand steps later.

## Try it

> [!TIP]
> **Try it**
>
> ```bash
> cargo test --release --test tree
> git apply tests/planted/merging-forgets-the-key-between.patch
> cargo test --release --test tree
> git apply -R tests/planted/merging-forgets-the-key-between.patch
> ```
>
> Which tests notice, and what do they say?

> [!NOTE]
> **What could be different**
>
> - **Change pages in place.** We write each changed page anew, from a list of its entries. Others move bytes around inside of the page, and only tidy up if there's no space. That saves some copying. But the whole page goes into the log anyway, as you'll see in the next chapter.
> - **Don't merge at all.** PostgreSQL only gives a page back when it's completely empty. In practice, most tables grow again.
> - **Share with a neighbour before splitting.** Then pages are fuller, for the price of changing three pages instead of two. That variant is called B\*-tree.

## Exercises

1. A tree has one leaf, and it's full. You add a key. How many pages are there afterwards, and which are they?
2. You delete all keys of a tree with three levels, from left to right. What happens to the root on the way?
3. Loading in order fills over 90%. What would you expect if the keys come at random, and why?

<details>
<summary><b>Solutions</b></summary>

1. Three, and page 0. The old leaf, the new leaf on its right, and a new root above them.
2. The leaves get empty and disappear, and with them the keys in the branches. At some moment, the root has a single child. Then that child becomes the root, and the tree is one level lower. At the end, one empty leaf is left.
3. About 69% on average (that's ln 2). A page is half full after a split, and full before the next one, and spends its time in between. Compare the sizes of the two files in `book/data/store-bench.txt`.

</details>

# Time

> **Source:** `runtime/src/time.rs`, `runtime/src/channel.rs`, `runtime/src/turns.rs` · **You'll learn:** how to wait for many moments at once, what cancelling really means, who has to clean up, and why a wakeup sometimes has to be passed on.

"Give me the answer, but don't wait longer than ten seconds." Every server needs that, for each request. With threads, it's surprisingly hard: how do you stop a thread that's blocked in a `read`? With futures, it takes six lines. Let's see why, and what the price is.

## Waiting for a moment

The reactor sleeps in `epoll_wait` anyway, and that takes a time limit. So we need the timer that's due next, and nothing else:

- All timers are in a sorted tree (`BTreeMap`), with the moment as the key.
- Before sleeping, look at the first one. That's the limit.
- After waking up, split the tree at the present moment, and wake everything before it.

> [!IMPORTANT]
> **Pause and predict**
>
> A worker sleeps in `epoll_wait`. Its next timer is in ten seconds, so that's its limit. Now another thread calls `sleep` with ten *milliseconds*. What's missing?

Somebody must interrupt the sleeper. It has set its alarm, and doesn't know that there's something earlier now:

```rust
{{#include ../../../runtime/src/reactor.rs:set_timer}}
```

Only the *first* timer matters, so most of them ring no bell.

The future itself is short:

```rust
{{#include ../../../runtime/src/time.rs:poll}}
```

It never comes too early. `epoll_wait` counts in milliseconds, and we round up. If we rounded down, the last millisecond would be a loop of "not yet, not yet, not yet".

## The timeout

```rust
{{#include ../../../runtime/src/time.rs:timeout}}
```

Ask the one, then ask the other. Whoever says `Ready` first wins. And then? The function ends, and its local variables are dropped. One of them is the future that wasn't fast enough.

**That's what cancelling means in Rust: the future is dropped, and never polled again.** No signal, no exception, no flag. It stood at some `.await`, and there it ends.

That's wonderfully simple, but it raises two questions.

## Question 1: who cleans up?

The dropped future had a waker in the reactor, for a socket or a timer. If it stayed there, a server with a timeout of a minute for each request would collect millions of dead timers. So everything that registers something has a `Drop` that takes it out again. In `time.rs` that's `Waiting`, and `net.rs` has one, too.

You can't see whether it works. The program runs correctly with the garbage, only more and more slowly. So a test looks inside: after 100,000 timeouts that didn't happen, there must be no timer left.

## Question 2: what's lost?

> [!IMPORTANT]
> **Pause and predict**
>
> A task waits in `write_all(&data)`, and a timeout drops it. How much of the data has been sent?

Nobody knows: nothing, a part, or everything except the last byte. Whoever uses this connection afterwards sends into the middle of a broken message. For each function, you need to know what happens if it's dropped:

| Function | If it's dropped while it waits |
|---|---|
| `read`, `accept`, `recv` | nothing is lost: they take something only in the moment in which they return it |
| `sleep` | nothing |
| `send` | the value wasn't sent, and it's gone |
| `write_all` | a part may have been written. The connection is no good any more |

That's called **cancel safety**. It's written in the documentation of each function, in ours and in Tokio's. Read it before you put something into a `race` that runs in a loop.

## A wakeup that has to be passed on

The nastiest case comes from the channel. It has a fixed number of places. If they're all taken, senders wait in a line, and each free place wakes the first one:

```rust
{{#include ../../../runtime/src/channel.rs:send}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Two senders wait. A place becomes free, and the first one is woken. *Before it runs*, its timeout is over, and it's dropped. What happens to the second one?

It waits forever, next to a free place. The wakeup was meant for "whoever is next", but it went to somebody who doesn't need it any more. So who gets a wakeup and doesn't use it must pass it on:

```rust
{{#include ../../../runtime/src/channel.rs:drop}}
```

This bug has been in many real libraries, because each part looks right by itself. You need three things at the same time: a line, a wakeup for a single one, and cancelling.

## Taking turns

There's another way to keep others waiting. A task reads from a connection that always has more data. `read` never says `Pending`, so the task never gives its thread back:

```rust
{{#include ../../../runtime/src/turns.rs:budget}}
```

Each turn has 128 operations. After that, `read` says `Pending` although there's data, and wakes itself at once. So the task goes to the back of the queue, and the others get their turn. Tokio does the same, and has the same number. (`give_back` is there, too. I should have read more closely.)

```rust
{{#include ../../../runtime/src/turns.rs:give_back}}
```

And this small function is the most expensive lesson of this part. My first version didn't have it: *asking* used up the budget, even if there was nothing yet. All tests were green, and so were 158 million random tasks. Then an independent reviewer let one task wait for 129 channels at once.

> [!IMPORTANT]
> **Pause and predict**
>
> The first 128 say "nothing yet", and each has used up one unit. What does number 129 say? And what happens then, and then, and then?

It says `Pending`, wakes the task at once, and was never really asked. So the task runs again, asks the first 128, and comes to 129 with an empty budget again. A whole processor is busy with waiting. If the value arrives in channel 129, nobody ever sees it. So: **waiting isn't doing.** Whoever has to wait after all gives the unit back.

Why had 158 million random tasks not found it? Because none of them ever waited for more than two things. Random tests only find what the dice can roll. Now they can.

There was a second half of this. A greedy task went to the back of the queue, but *the reactor* was only asked after every 61st turn. With one thread, timers came up to 9 milliseconds late. I only saw it because ThreadSanitizer slowed everything down, and a test failed there. Now we look at the reactor directly after a turn that used up its budget.

> [!WARNING]
> **Common mistake: computing in a task**
>
> The budget counts operations, not time. A loop that adds numbers for a second has no `.await`, and nobody can interrupt it. Give such work to `unblock`, which has threads of its own, or call `yield_now().await` now and then.

> [!NOTE]
> **What could be different**
>
> - **A timer wheel** instead of a tree: 64 slots for the next 64 milliseconds, 64 for the next seconds, and so on. Putting something in and taking it out is a matter of a few instructions, however many there are. Tokio and Linux do that. Our tree is a `shortcut:` in the code.
> - **Cancelling as a message**: Go gives each function a `Context`, and the function looks at it now and then. More to write, and you can forget it, but nothing ends in the middle.

## Exercises

1. In `timeout`, why do we ask the future first, and not the timer?
2. `Sleep::reset` moves a timer. When would a server use that, instead of making a new one for each request?
3. Why does `poll_budget` call `wake_by_ref` before it says `Pending`?

<details>
<summary><b>Solutions</b></summary>

1. If both are ready, then the answer is there. It would be a pity to throw it away because of a microsecond. The test is called `ready_wins`. There's one exception: a task that has used up its turn hears "not yet" even from something that's ready. If the timeout then waited politely, a greedy future could switch it off.
2. For "close the connection if nothing has come for 30 seconds". It moves with each request, and one timer lives as long as the connection.
3. The contract: whoever says `Pending` must make sure that somebody calls the waker. No socket will do it here, because nothing is missing. So we do it ourselves.

</details>

# Many Threads

> **Source:** `runtime/src/task.rs`, `runtime/src/queue.rs`, `runtime/src/idle.rs`, `runtime/src/scheduler.rs` · **You'll learn:** five states that keep a task from getting lost, how threads steal from each other, how to go to sleep without missing anything, and how to try *every* order of the threads.

One thread was easy. Now eight workers share all tasks, and any of them may be anywhere at any moment. This is the most difficult chapter of this part. It's also the one with the most mistakes that I really made.

## A task may only run once at a time

A task is polled by worker 1. Meanwhile, somebody calls its waker. If the waker simply put the task into a queue, worker 2 could take it and poll it *at the same time*. Two threads would change the same state machine.

So each task has a small number with five states:

```rust
{{#include ../../../runtime/src/task.rs:states}}
```

```mermaid
stateDiagram-v2
    [*] --> READY: spawn
    READY --> RUNNING: a worker takes it
    RUNNING --> DONE: Ready
    RUNNING --> IDLE: Pending
    IDLE --> READY: wake
    RUNNING --> WOKEN: wake
    WOKEN --> READY: Pending
    WOKEN --> DONE: Ready
    DONE --> [*]
```

> [!IMPORTANT]
> **Pause and predict**
>
> Imagine there was no WOKEN, and a wake during RUNNING did nothing: "it's running anyway". Which wakeup gets lost?

The task has just looked at its socket, found nothing, and is about to return `Pending`. Now the data comes, and `wake` does nothing. The task goes to IDLE, and stays there. It's the lost letter again. WOKEN means: "it has to run once more, whatever it says".

Only the change from IDLE to READY puts a task into a queue. So it's there at most once, however often it's woken.

```rust
{{#include ../../../runtime/src/task.rs:wake}}
```

The comment in there is about something subtle. If the state is READY already, there's nothing to change. Why write anyway? Somebody has put news somewhere and calls `wake` to say: "look at it". The worker that runs the task next must *see* this news. Between processors, that's only guaranteed if one writes something (release) that the other one reads afterwards (acquire). You know this from [Part I](../alloc/threads.md). A `wake` that only looks and goes away again passes nothing on.

I'd never have found that with a normal test. On x86, it even works by accident nearly always.

## Trying every order

[`loom`](https://github.com/tokio-rs/loom) is a tool that comes from Tokio. You write a small test with two or three threads. `loom` runs it again and again, and each time it switches between the threads somewhere else, until it has been through all possibilities (within a limit that you choose). It also knows that a processor may show old values, and tries those too.

```rust
{{#include ../../../runtime/src/tests/every_order.rs:wake_against_idle}}
```

> [!TIP]
> **Try it**
>
> Plant the mistake with the `wake` that doesn't write, and let `loom` look for it:
>
> ```bash
> git apply tests/planted/wake-without-writing.patch
> RUSTFLAGS="--cfg every_order" cargo test --release --lib every_order
> git apply -R tests/planted/wake-without-writing.patch
> ```

```text
test tests::every_order::wake_against_idle ... FAILED
...
thread 'tests::every_order::wake_against_idle' panicked at src/tests/every_order.rs:47:9:
the wakeup got lost
```

It took a fraction of a second. And it found a mistake that I had *not* planted. In my first version, a task first said "done" and then stored its result. A `JoinHandle` that asked exactly in between concluded that somebody must have taken the result already, and panicked. It's a window of a few nanoseconds.

But `loom` only sees what you show it. It can't run sockets, and with more than two or three threads it never finishes. Keep that in mind for the bug at the end of this chapter.

## Queues, and thieves

If all workers shared one queue, they'd all wait for its lock. So each has its own, with 256 places, and only takes from the shared one when its own is empty. A worker without any work goes to another one, and steals *half* of its tasks:

```rust
{{#include ../../../runtime/src/queue.rs:steal}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> The thief claims the tasks first, copies them, and then says that it's done. Why not copy first, and then claim them all at once? If the claim fails, it could simply forget the copies.

Because the owner doesn't stand still. While the thief copies, the owner could take the same task, and write a new one into its place. The thief would read something that's being written at that moment: half of an old task and half of a new one. Even if it throws that away later, Rust (and C) forbid the read itself. So there are two positions in `front`: up to where tasks are *taken*, and up to where thieves are *done*. The owner may write only up to the second.

Half, and not one: then the thief is busy for a while, and doesn't come back at once.

## Fair to everybody

Two tasks in a worker's own queue that wake each other could keep it busy forever. Tasks in the shared queue would never run. So every 61st time, a worker looks there first:

```rust
{{#include ../../../runtime/src/scheduler.rs:work}}
```

Why 61? It's from Go, and Tokio began with it, too. It should be rare enough to cost nothing. That it's a prime number keeps it from falling into step with a pattern in the program.

## Falling asleep

A worker has found nothing, anywhere. If it goes on looking, it uses a processor for nothing. If it sleeps, somebody must wake it when there's work. You know what comes now:

```rust
{{#include ../../../runtime/src/idle.rs:lie_down}}
```

**Announce yourself, then look again.** First onto the list of sleepers, then one last look into all queues. On the other side, first the task goes into the queue, and then we look whether somebody sleeps. At least one of the two sees the other.

At least, if the processor plays along. It may delay a write, and do the next read first. Then both would look before anybody sees anything. `fence(SeqCst)` forbids exactly that. It's one of the few cases where acquire and release aren't enough. (`no-fence-when-waking` is one of our planted mistakes, and only `loom` catches it.)

`searching` saves work: as long as one worker is on the search, nobody else has to be woken. But whoever is the *last* to search, and finds something, must wake the next one. Otherwise the rest would lie there.

## Who watches the door?

One of the sleeping workers doesn't sleep in its bed, but in `epoll_wait`. It's the only one who hears about sockets and timers.

> [!IMPORTANT]
> **Pause and predict**
>
> A question arrives. This worker wakes up, takes the task, and it computes for a whole second. All others are asleep. What happens to the timers of the other tasks?

Nobody is at the door any more, so they're a second late. My test measured 986 milliseconds. So whoever leaves the reactor to do something wakes somebody who takes over:

```rust
{{#include ../../../runtime/src/scheduler.rs:hand_on}}
```

I expected this to be expensive, because each event now wakes two workers. I measured it, with and without, and couldn't see a difference in the noise.

## One word

Everything was written, `loom` was content, and one test hung: a thousand tasks at once, again and again. All workers were asleep, and 785 tasks were waiting.

So I took our debugger from Part II, joined the hanging program, and asked each thread for its callers. (It's made for C. It works for Rust well enough.) Everybody stood where they should. Then I looked at the numbers. Worker 0's bed said "at the reactor". The reactor said "nobody is here". Both can't be true. This was the function that takes the place there:

```rust,ignore
pub fn try_hold(&self) -> Option<Turn<'_>> {
    (!self.held.swap(true, AcqRel)).then_some(Turn(self))
}
```

> [!IMPORTANT]
> **Pause and predict**
>
> `Turn` has a `Drop` that sets `held` back to `false`. What does this function do if somebody else is already there?

`then_some` takes a *value*. So `Turn(self)` is built first, in any case, before anybody looks at the condition. If the answer is no, the value is thrown away. Its `Drop` runs, and opens the door for somebody else. *Asking whether the place is free made it free.*

So two workers waited at the reactor. When the doorbell rang for the one, the other one woke up, answered it, and went back to sleep. The right version is `.then(|| Turn(self))`: with a function, which is only called if the answer is yes.

`loom` couldn't see that, because the reactor wasn't part of its small world. A test with real threads found it, and a debugger explained it. You need all of them.

> [!WARNING]
> **Common mistake: guards that nobody wants**
>
> A value with a `Drop` does something when it disappears, even if you've never used it. `then_some`, `unwrap_or` and `ok_or` all build their argument in advance. For numbers it doesn't matter. For guards, use `then`, `unwrap_or_else` and `ok_or_else`.

> [!NOTE]
> **What could be different**
>
> - **No stealing.** Each connection stays with one thread for its whole life. Nothing is shared, and nothing needs a lock. nginx does that, and in Rust there are `glommio` and `monoio`. It's fast if all connections have about the same work. If one has much more, its neighbours suffer.
> - **A thread of its own for the reactor.** Then the question about the door doesn't come up. But each event has to go from one thread to another. `smol` does that.
> - **A place for the next task.** If a task wakes another one, it's probably about the same data, so Tokio runs that one right away, before the queue. That's one reason why its `spawn` is faster than ours with several threads.

## Exercises

1. Why does only IDLE to READY put the task into a queue, and not RUNNING to WOKEN?
2. A thief finds that another thief is already at work on this queue. We give up and go to the next worker. Why not wait?
3. What does `quiet` in `wake_them` do, and what would happen without it? Try it: remove it, and run the tests.

<details>
<summary><b>Solutions</b></summary>

1. In RUNNING, a worker holds the task. It sees the WOKEN when it's done with `poll`, and puts the task into its own queue itself. If the waker did it as well, the task would be there twice.
2. The other one is just taking half of it, so there isn't much left to get. And as long as two thieves wait for each other, neither of them works.
3. If the reactor brings 100 wakers at once, each `wake` would call somebody. `quiet` collects them, and `hand_on` calls one afterwards, who calls the next if there's enough for them. Without it, everything still works, only with more needless wakeups. So the tests stay green.

</details>

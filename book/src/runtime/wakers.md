# Who Wakes Me?

> **Source:** `runtime/src/simple.rs`, `runtime/examples/lost_wakeup.rs` · **You'll learn:** what a waker is, a whole runtime in 250 lines, and how a wakeup gets lost.

A future has said `Pending`. When do we ask again?

The easy answer is: all the time. It works, and uses a whole processor for nothing. The good answer: the future itself knows best what it's waiting for. So it must tell somebody to wake it. For that, it gets a **waker** with each `poll`, inside of the `Context`.

A waker is a small thing with one ability: `wake()` means "ask this task again". You can clone it, keep it, and call it from any thread. The contract is short:

> Whoever says `Pending` must have made sure that the waker will be called.

There's no check for that, and no error. If somebody forgets it, the task sleeps forever.

## What our waker knows

```rust
{{#include ../../../runtime/src/simple.rs:waker}}
```

It's the number of a task, and the way to the queue. `Wake` is a trait of the standard library: implement it for something in an `Arc`, and it becomes a `Waker`. If you read other runtimes, you'll find a table of four functions instead (`RawWakerVTable`), filled by hand with `unsafe`. It does the same, and can save an allocation. We don't need it.

The doorbell is for the case that the runtime sleeps while another thread calls `wake`. It's an `eventfd`, a file whose only content is a number. Writing to it wakes whoever waits for it with `epoll`.

## The loop

And that's a runtime:

```rust
{{#include ../../../runtime/src/simple.rs:run}}
```

Take everything that's ready, poll each once, and then wait for the world outside. What isn't done goes back into the table, *not* into the queue. It only gets back into the queue by its waker.

```rust
{{#include ../../../runtime/src/simple.rs:wait}}
```

`epoll_wait` gets the time until the next timer, so that one system call can wait for everything at once: sockets, timers, and the doorbell.

> [!TIP]
> **Try it**
>
> ```bash
> cargo run --example simple_echo
> ```
>
> In another terminal: `nc 127.0.0.1 8080`, and type something. Open several. Then look with `strace -p $(pgrep simple_echo)` how quiet it is as long as you don't type.

## A wakeup gets lost

Now something that goes wrong. A thread brings a letter, sets `full`, and calls the waker if there is one. The task waits for the letter:

```rust
{{#include ../../../runtime/examples/lost_wakeup.rs:wrong}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> It looks right, and nearly always is. Find the moment where it isn't.

```bash
cargo run --release --example lost_wakeup
```

```text
20000 letters
```

And that's it. It has been standing there since then. In five runs, it got stuck between the first and the 100,000th letter, each time somewhere else. This is what happened:

1. The task looks: `full` is `false`.
2. *Now* the thread sets it to `true`, and looks for a waker. There's none yet, so it goes home.
3. The task stores its waker and goes to sleep.

The letter is there, the task sleeps, and nobody will ever call again. It needs only a change of two lines:

```rust
{{#include ../../../runtime/examples/lost_wakeup.rs:right}}
```

First say how we can be reached, *then* look. If the letter comes before our look, we see it. If it comes later, the thread sees our waker. There's no gap between them any more. (`cargo run --release --example lost_wakeup -- right` delivers all 200,000.)

Remember this pattern: **announce yourself, then look again.** You'll meet it in this part four more times: at the sockets, when a worker goes to sleep, when a task goes from running to waiting, and in the channel. Each time something else is waiting for something else, and each time it's the same mistake.

> [!WARNING]
> **Common mistake: testing it a few times**
>
> With one letter, this program works. With a thousand, it nearly always works. On your laptop you'd call it finished, and on a server with 5,000 requests per second it hangs before lunch. In [chapter 6](threads.md), we let a tool try *every* order of the threads, instead of hoping for the right moment.

## Where the simple one isn't enough

- **One thread.** Your laptop has more processors, and they're bored.
- **One waiter for each socket.** Reading and writing at the same time doesn't work.
- **No results.** `spawn` gives nothing back, and a panic ends everything.
- **Nothing can be cancelled**, except by the end of the program.
- **A greedy task** keeps the others waiting for as long as it likes.

But it's a complete runtime, and you've read nearly all of it. The next chapters replace its parts one by one.

> [!NOTE]
> **What could be different**
>
> - **Poll everything whenever something happens.** Then the waker needn't know which task it belongs to. Small runtimes for microcontrollers do that, for a handful of tasks.
> - **Ask with a `Poll` that has a reason**, such as "I'm waiting for socket 5". Then the runtime could see what a task is waiting for. Rust decided for the waker, because then anybody can invent a new thing to wait for, without the runtime knowing about it.

## Exercises

1. In `wake`, the doorbell only rings if we're on another thread. Why is that enough?
2. A task is woken twice before it runs. How often is its number in the queue, and is that a problem?
3. Why does `run` take the task out of the table while it's being polled?

<details>
<summary><b>Solutions</b></summary>

1. If the waker is called on the runtime's own thread, then that thread is awake: it's running a task, or handling events. Before it sleeps, it looks into the queue.
2. Twice, so it's polled twice. That's allowed: a future must be able to live with a `poll` that nobody needed. It only costs time. The states in [chapter 6](threads.md) avoid it.
3. The task may call `spawn`, and that changes the table. If the table were borrowed at that moment, `RefCell` would panic.

</details>

# The Real One: Tokio

> **You'll learn:** to find the ideas of this part in the runtime that most Rust servers use, what it does better, where a first contribution could fit, and how to talk about all this in an interview.

[Tokio](https://github.com/tokio-rs/tokio) is the runtime under most servers written in Rust. Its code is large, but you know its skeleton already. That's not an accident: ours follows it in many places.

All links go to version **1.55.0** from December 2026. Newer ones will look different.

## Following a wakeup

Data arrives at a socket. What happens until your task runs?

1. A worker sleeps in the [`turn`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/io/driver.rs#L197) of the driver. That's our `Turn::wait`, down to the name. It gets a list of events.
2. For each event, [`ScheduledIo::wake`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/io/scheduled_io.rs#L251) collects the wakers, as our `something_new` does. It also counts the news. There it's called a *tick*.
3. The waker changes the state of the task: [`transition_to_notified_by_val`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/task/state.rs#L215).
4. The task goes into the queue of this worker, or is [stolen](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/queue.rs#L417) by another one.
5. [`run_task`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/worker.rs#L672) runs it.

> [!IMPORTANT]
> **Pause and predict**
>
> Open [`transition_to_idle`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/task/state.rs#L151). It has no state called WOKEN. How does Tokio know that a running task was woken in the meantime?

With separate bits: RUNNING and NOTIFIED can be set at the same time. It's the same idea in another form. The number also contains a counter of all references to the task, because Tokio doesn't use `Arc`. So a single atomic step can change the state *and* release the task.

## What's the same, and what isn't

| Ours | Tokio | What's different |
|---|---|---|
| `Ring`, 256 places, `front` with two positions | [`queue.rs`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/queue.rs#L56) | nearly nothing. Ours is modelled on it |
| the shared queue every 61st time | [`tuned_global_queue_interval`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/stats.rs#L56) | it measures how long tasks take, and chooses the number so that the shared queue gets its turn about every 200 microseconds |
| `lie_down`, look again | [`transition_worker_to_parked`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/idle.rs#L86) | both counters in one number |
| nothing | [`lifo_slot`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/scheduler/multi_thread/worker.rs#L125) | the task that was woken last runs next. Its data is still in the cache |
| a `BTreeMap` of timers | [a wheel](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/runtime/time/wheel/mod.rs#L22) | putting in and taking out doesn't get slower with many timers |
| 128 operations in a turn, and `give_back` | [`Budget`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/task/coop/mod.rs#L115) | the same number, but also in its locks, timers and most other things |
| 11 tests with `loom` | [whole files of them](https://github.com/tokio-rs/tokio/tree/tokio-1.55.0/tokio/src/runtime/tests) | `loom` was made for this |

## The nine-day-old bug

Remember [the read that needn't happen](sockets.md)? If a read returns less than there was space for, the socket is empty. Here's how Tokio decides that now, in [`poll_evented.rs`](https://github.com/tokio-rs/tokio/blob/tokio-1.55.0/tokio/src/io/poll_evented.rs#L325): only if fewer than 1 GiB were moved.

That limit came with [pull request 8931](https://github.com/tokio-rs/tokio/pull/8931) on 19 December 2026, from somebody outside of the project: 20 lines added, 6 removed. Its description needs three sentences. When a read returns fewer bytes than requested, Tokio takes the source as drained. But systems cap a single read, so data can be left, and no new event arrives. So keep the readiness if the cap may have been hit.

Read it. Then look at how small it is, and how much you must have understood to write it. You have, after this part.

## Build it and run its tests

```bash
git clone --branch tokio-1.55.0 https://github.com/tokio-rs/tokio ~/cloud-build/tokio
cd ~/cloud-build/tokio
cargo test -p tokio --features full --lib
cargo test -p tokio --features full --test rt_threaded --test tcp_stream --test time_sleep
```

It took me a minute. The tests with `loom` run like this, and the folder [`docs/contributing`](https://github.com/tokio-rs/tokio/tree/tokio-1.55.0/docs/contributing) explains the settings:

```bash
cd tokio
LOOM_MAX_PREEMPTIONS=2 LOOM_MAX_BRANCHES=10000 RUSTFLAGS="--cfg loom --cfg tokio_unstable -C debug_assertions" \
    cargo test --lib --release --features full -- --nocapture sync::tests::loom_notify
```

> [!TIP]
> **Try it**
>
> Break it! In `tokio/src/task/coop/mod.rs`, change `Budget(Some(128))` to `Budget(None)`, so that nobody has to take turns any more. Run the tests `coop_budget`, `rt_threaded` and `rt_common`. Give the last one a limit (`timeout 75 cargo test ...`), because one of its tests never ends. You know why.

## Your first contribution

From June to December 2026, Tokio merged 422 changes. These are recent small ones from outside:

| Change | Lines |
|---|---|
| [Fix typos in comments](https://github.com/tokio-rs/tokio/pull/8881) | 6 |
| [Say what `reserve_many` does with too large a number](https://github.com/tokio-rs/tokio/pull/8963) | 7 |
| [Keep readiness after capped reads](https://github.com/tokio-rs/tokio/pull/8931) | 26 |

How to begin:

1. **Read the documentation of one function that you use, as if you were a lawyer.** What if the number is 0? What if it's dropped in the middle? If the text doesn't say it, find out with a small program, and add the sentence. That's how the second one in the table began.
2. **Look at the issues** with [`E-help-wanted`](https://github.com/tokio-rs/tokio/issues?q=is%3Aopen+label%3AE-help-wanted) or `E-easy`. Many are old, and some are harder than they look. Ask in the issue before you begin.
3. **Smaller doors:** [`loom`](https://github.com/tokio-rs/loom) lists in its README what it can't do. [`polling`](https://github.com/smol-rs/polling) is a thin layer around `epoll`, and after our `sys.rs` you can read all of it.
4. **Look at the form.** The first line is like `io: keep readiness after capped reads`: the module, then a verb, in lowercase, without a period. The body should say what goes wrong and why, in about three sentences, and *not* that you've run the tests.

I found no rules about AI in Tokio's documents in December 2026. That's not a permission. Say what you used, and only send what you can explain yourself, line by line. The people who read it do that in their free time.

## Questions that you may hear in an interview

Say your answer out loud before you open it.

<details>
<summary><b>1. What does <code>async</code> do in Rust?</b></summary>

The compiler turns the function into a state machine: a value that remembers where it stopped and what it still needs. Calling it only builds this value. A runtime must poll it, and each poll goes on until the next place where it has to wait.

</details>

<details>
<summary><b>2. When would you use threads instead?</b></summary>

With few connections, or if each has much to compute. Threads are simpler, and the kernel shares the processor fairly. Async pays off when there are many tasks that mostly wait, because a waiting task needs a few hundred bytes up to some KiB, and a thread tens of KiB, also in the kernel.

</details>

<details>
<summary><b>3. What's a lost wakeup?</b></summary>

A task looks, finds nothing, and goes to sleep. The news arrives in between, when nobody is registered yet. So the order must be: register first, then look again. The same pattern is needed between any two threads where one sleeps and the other wakes.

</details>

<details>
<summary><b>4. What's the difference between edge- and level-triggered?</b></summary>

Level: "there's something to read", again and again, as long as it's true. Edge: only when something new arrives. Edge needs fewer calls, but you have to read until it says "would block", or you wait for news that never comes.

</details>

<details>
<summary><b>5. How does work stealing work, and why half?</b></summary>

Each worker has its own queue. If it's empty, it takes half of the tasks from another one. With a single task, it would be back right away. With all of them, the other one would have to steal next. Half shares the work with few meetings.

</details>

<details>
<summary><b>6. What happens if you call a blocking function in an async task?</b></summary>

It keeps the whole worker thread. All tasks that wait for this worker stand still, and with as many such calls as there are workers, the whole program does. Use `spawn_blocking`, which has threads of its own, or an asynchronous version of the function.

</details>

<details>
<summary><b>7. What does it mean that a function is cancel safe?</b></summary>

Cancelling a future means dropping it at an `.await`. A function is cancel safe if nothing is lost then. `read` is: it takes data only when it returns. `write_all` isn't: a part may have been sent, and nobody knows how much. That matters most in a `select!` in a loop.

</details>

<details>
<summary><b>8. Why does <code>Pin</code> exist?</b></summary>

A future can contain references to its own local variables. If it were moved, they'd point to the old place. `Pin` promises that it won't be moved any more, and `poll` demands that promise.

</details>

<details>
<summary><b>9. What's the difference between <code>epoll</code> and <code>io_uring</code>?</b></summary>

`epoll` says when something is ready, and then you do the reading yourself, with one more call. With `io_uring`, you hand in the reading itself, and get the result, many at once with one call. It's faster in some cases, and works for files too. But the kernel owns your buffer meanwhile, which fits badly with futures that can be dropped at any time.

</details>

<details>
<summary><b>10. Your service has a good average, but some requests take a second. Where do you look?</b></summary>

First at the slowest 1%, not the average. In an async service, I'd look for a task that computes or blocks for a long time, because everybody else on its worker waits. Then for queues that get longer than expected, and whether some connections are served much more often than others. I'd measure the time between "woken" and "runs", and add load until it shows.

</details>

## What you've built

The four questions of a systems engineer:

1. **Who owns this?** Whoever has moved the state to RUNNING owns the future. Nobody else may even look.
2. **What does it cost?** Waiting should cost memory and nothing else: 5 KiB for each connection, and 0 milliseconds.
3. **What if it stops right here?** Between looking and sleeping. Between waking and running. That was the question of the whole part.
4. **How would I know?** Try every order, with `loom`. Try millions of random ones. And break it on purpose: 22 planted mistakes, and the right test must catch each one.

In the next part, we'll go below the sockets, and build TCP itself.

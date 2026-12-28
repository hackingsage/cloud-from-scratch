# Real Programs

> **Source:** `runtime/examples/hyper_server/`, `runtime/src/blocking.rs`, `runtime/bench/` · **You'll learn:** how to put a web server that somebody else wrote onto our runtime, what to do with work that blocks, how a runtime ends, and how we compare with Tokio, honestly.

An echo server proves little. [`hyper`](https://hyper.rs) is the HTTP library inside of many Rust servers. Its authors didn't want to choose a runtime for you, so it asks for the few things that it needs:

```rust
{{#include ../../../runtime/examples/hyper_server/io.rs:io}}
```

Reading, writing, sleeping. That's all, and `hyper` doesn't notice that Tokio isn't there. A test makes sure of it: inside of the server, it asks for Tokio's runtime and must not find any.

```bash
cargo run --release --example hyper_server -- /tmp
```

```text
$ curl http://127.0.0.1:8080/
Hello from a runtime made by hand.
$ curl http://127.0.0.1:8080/panic
curl: (52) Empty reply from server
$ curl http://127.0.0.1:8080/
Hello from a runtime made by hand.
```

The page `/panic` does what it says. Its connection ends, and everything else goes on. `run` in `task.rs` catches the panic, and whoever waits for the task gets it as an error.

The large test, `tests/real.sh`, goes further. One file of 1 GiB arrives with the right checksum. 200 downloads run at once. Clients are killed in the middle. 10,000 connections stay open, and while nobody asks anything, the server uses **0 milliseconds** of processor time in ten seconds. Then our debugger from Part II joins it in the middle of its work, looks at every thread, and leaves. And at the end, all of it runs again on our allocator from Part I.

> [!TIP]
> **Try it**
>
> While downloads were running, the debugger showed two workers in the same place: they were waiting for a lock *inside of `free`*, in the C library. A blocking thread had allocated the memory for a piece of the file, and a worker freed it. You've read a whole [chapter](../alloc/threads.md) about that.

## What blocks

Files are a problem. `epoll` refuses them: a file on a disk is "always ready", says Linux, and then `read` takes ten milliseconds anyway. Looking up a name such as `example.com` blocks, too. And a long calculation keeps its worker busy.

> [!IMPORTANT]
> **Pause and predict**
>
> We have four workers, and four tasks read a slow file at the same moment. What do the other 9,996 connections do?

They wait. So such work gets threads of its own, where it may block as long as it likes:

```rust
{{#include ../../../runtime/src/blocking.rs:work}}
```

A piece of work is simply a task with another scheduler: `unblock(f)` gives you a `JoinHandle`, like `spawn`. There are at most 64 of these threads. They start when they're needed, and end after ten seconds without work.

What they can't do is stop. A future is dropped at an `.await`, but a normal function has none. If you `abort` it after it has begun, it goes on to its end, and nobody looks at the result.

## The end

```rust
{{#include ../../../runtime/src/scheduler.rs:end}}
```

When `block_on` returns, there may still be 10,000 tasks. Each has files, memory, and perhaps a `Drop` that does something important. Forgetting them would be easy, and wrong. So each is cancelled, and a worker drops it. The last one says that it's over, and then all threads end.

The hard part is what happens *during* that. A task that's being dropped may call `spawn`. It gets a handle that says `Aborted`, instead of a deadlock. The test `spawns_while_dropped` does this and other unfriendly things.

How do we know that nothing is forgotten? `tests/random.rs` rolls dice: tasks that spawn others, abort them, send messages, race, panic. In the end, each must have been dropped exactly once. In 39 minutes, that was 1.3 million random programs with 158 million tasks, without a mistake. Before that, it had found two, both in the test itself. And it had a blind spot that [cost me dearly](time.md). Since then, its tasks also wait for hundreds of things and talk over sockets, and 196 million more have gone by.

## Next to Tokio

Five rounds in random order, medians, in a Fedora VM on a Core Ultra 9 185H. The server has four processors and the client four others. Each connection sends 64 bytes, waits for them to come back, and sends again. Questions per second, in thousands:

| Connections | 10 | 1,000 | 10,000 |
|---|---|---|---|
| **Ours**, 4 threads | 128 | 459 | 366 |
| **Tokio**, 4 threads | 111 | 394 | 368 |
| One thread for each connection | 117 | 302 | 230 |
| `hyper` on ours | 105 | 337 | 292 |
| `hyper` on Tokio | 116 | 329 | 253 |

The two are equal, within the noise. It may look as if ours won here and there. But single rounds differ by 30% and more, and in an earlier measurement the same rows were level. That needs an explanation, because Tokio has had ten years, and ours a few days.

The explanation is that this test hardly measures the runtime. Most of the time goes into system calls: `read`, `write`, `epoll_wait`. Both make the same ones. Where the runtime itself counts, Tokio is ahead:

| Nanoseconds | Ours, 1 thread | Tokio, 1 thread | Ours, 4 threads | Tokio, 4 threads |
|---|---|---|---|---|
| Start a task and wait for it | 297 | **236** | 1,297 | **674** |
| Start a million tasks, for each | 624 | **517** | 899 | **485** |
| There and back through channels | **222** | 271 | 1,130 | **821** |

And Tokio does all that on Linux, macOS, Windows and more, with processes, signals, UDP, and tools for looking inside.

### One thread, and `io_uring`

| Connections, one thread | 10 | 1,000 | 10,000 |
|---|---|---|---|
| Ours | 159 | 190 | 153 |
| Tokio | 166 | 179 | 176 |
| `simple.rs` | 135 | 123 | 105 |
| `io_uring`, by hand | **200** | **261** | 129 |

`io_uring` hands in many wishes with one system call. With 1,000 connections, that's over a third more answers. It's 200 lines, in `bench/src/bin/uring.rs`, and worth reading.

But look at the last column. Did it get slow? I looked at how long the answers took, and found the most interesting line of the whole table:

| 10,000 connections, one thread | Half of the answers | The slowest 1% |
|---|---|---|
| Ours | 1 ms | **1,460 ms** |
| Tokio | 1 ms | **1,718 ms** |
| `simple.rs` | 94 ms | 107 ms |
| `io_uring` | 76 ms | 82 ms |

> [!IMPORTANT]
> **Pause and predict**
>
> `simple.rs` and `io_uring` serve everybody in turn. With ours and Tokio, some get an answer after one millisecond, and others wait for more than a second. Where do those wait? Think of the 256 places in a worker's queue.

What doesn't fit goes into the *shared* queue. As long as a worker has something in its own, it only looks there every 61st time. So those who made it into the own queue are served again and again, and the others wait outside. To check that, I made the queue so large that everything fits. Half of the answers took 66 to 70 milliseconds and the slowest 1% no more than 100, and there were a third fewer of them.

So nobody is better here. Serving a few connections again and again is fast, because their data is still in the processor's cache. It's unfair, too. If somebody shows you only the number of questions per second, ask for the slowest 1%.

> [!WARNING]
> **Common mistake: believing the first measurement**
>
> My first one said that Tokio was 1.5 times as fast, and that was a [real difference](sockets.md). The second one failed: three servers didn't answer within a minute. That was the *client's* fault. It sent questions on the first connections while it was still opening the others, so the server never got around to accepting them. Both numbers would have looked fine in a table.

> [!NOTE]
> **What could be different**
>
> - **`unblock` for everything?** Early runtimes for files did that, and Tokio still does by default. With `io_uring`, files can be really asynchronous.
> - **No end at all.** Many programs never stop their runtime. They just call `exit`. It's fast, but then no `Drop` runs, and half-written files stay behind.

## Exercises

1. The example server only gives out files that lie directly in its folder. Which line makes sure that `/file/../../etc/passwd` doesn't work? What about a link inside of the folder that points out of it?
2. Why does `poll_flush` do nothing?
3. A client sends its question one byte per second. How long does our server play along, and who decides that?

<details>
<summary><b>Solutions</b></summary>

1. `name.contains(['/', '\\', '\0'])`, together with `starts_with('.')`. A link is followed: whoever may create links in this folder may publish files. For a server where strangers can do that, you'd have to forbid it.
2. A flush sends what was collected. We don't collect anything: each `write` goes directly to Linux.
3. 30 seconds: `header_read_timeout` in `server.rs`. `hyper` measures it with *our* timer, which it got from `Clock`. Without such a limit, anybody could keep all of your connections busy with a slow trickle. That attack has a name: Slowloris.

</details>

# What Waiting Costs

> **Source:** `runtime/bench/src/bin/threads.rs`, `runtime/src/sys.rs` · **You'll learn:** why a thread for each connection is a good idea until it isn't, what a waiting thread costs, and how one thread can wait for everything at once.

A server does something odd most of the time: nothing. It waits for the next question, for a database, for a slow phone somewhere in a train. In this part we build a thing whose whole purpose is **to wait well**. In Rust it's called an *async runtime*, and you may know it as `#[tokio::main]`.

## The obvious server

One thread for each connection:

```rust
{{#include ../../../runtime/bench/src/bin/threads.rs}}
```

It's short, and everybody understands it. `read` waits until something comes. Meanwhile, Linux gives the processor to others. Don't let anybody tell you that this is wrong. For a hundred connections, it's the best solution.

> [!IMPORTANT]
> **Pause and predict**
>
> Now 10,000 people keep a connection open, and most of them do nothing. What does this server need for that? Guess the memory.

I tried it, in the Fedora VM. Each connection sent one question, and then all were quiet:

| 10,000 quiet connections | Threads | Memory of the process | Kernel stacks and page tables |
|---|---|---|---|
| One thread for each | 10,001 | 136 MiB | 196 MiB |
| Our runtime | **5** | **49 MiB** | **0.4 MiB** |

(Raw data: `book/data/runtime-extra.txt`.) The second column of memory is easy to overlook, because `top` doesn't show it. For each thread, *the kernel* has a stack, too. Per connection, that's 34 KiB altogether against 5.

And if they're not quiet? With 10,000 connections that all ask as fast as they can, the threads answered 230,000 questions per second and our runtime 366,000. Half of the answers took longer than 35 milliseconds with threads, and longer than 2.6 with ours. Each question wakes a thread, and Linux has to choose between thousands of them.

So threads aren't slow. They're just too large for doing nothing.

## Waiting for everything at once

The way out is to turn the question around. Not "wait until *this* socket has something", but "**which** of my sockets have something?" Then a single thread can wait for all of them.

Linux has `epoll` for that. It's a list inside of the kernel, and you need three calls:

```rust,ignore
let epoll = epoll_create1(0);                  // an empty list
epoll_ctl(epoll, EPOLL_CTL_ADD, socket, ...);  // "watch this one, too"
epoll_wait(epoll, events, ...);                // sleep until something happens, and say where
```

`sys.rs` has a thin Rust layer around it. The important thing is what it costs: `epoll_wait` only tells you about the sockets where something has *happened*. Whether you watch ten or ten thousand makes no difference to it. Its predecessors `select` and `poll` had to be told the whole list each time.

For this, the sockets must be **non-blocking**. Normally, `read` waits if there's nothing. A non-blocking one comes back at once and says `EWOULDBLOCK`: "I would have to wait now". In Rust, that's the error `WouldBlock`, and it's the most important error in this part. It isn't one.

## And what does it look like then?

> [!IMPORTANT]
> **Pause and predict**
>
> With threads, the program *remembers* where each connection is: it stands somewhere in the middle of its loop, with its local variables. If one thread serves all of them, who remembers that?

You do. That's the price. For each connection, you'd write down: "has sent half of its question, 312 bytes so far". When something arrives, you look it up, go on for a bit, and write down the new state. People have written servers like that for thirty years, and it works. nginx is one. But a simple loop becomes a table of states, and nobody can read it any more.

This is where `async` comes in. **You write the simple loop, and the compiler makes the table of states from it.** The next chapter shows how. What the compiler doesn't have is somebody who waits with `epoll`, and wakes the right one at the right moment. Rust leaves that to a library. That's what we're building.

## The plan

```mermaid
flowchart LR
    S["spawn"] --> Q["queues of ready tasks"]
    Q --> W["worker threads: poll the task"]
    W -- "not ready yet" --> R["the task waits: for a socket or a time"]
    R -- "epoll or a timer calls its waker" --> Q
```

1. First by hand: [what a future is](future.md), and [who wakes it](wakers.md). At the end of that, we'll have a complete runtime in 250 lines, on one thread.
2. Then each of its parts again, properly: [sockets](sockets.md), [time](time.md), [many threads](threads.md).
3. And then it has to prove itself: [with a real web server](real-programs.md), next to Tokio.

> [!NOTE]
> **What could be different**
>
> - **Processes** instead of threads: PostgreSQL starts one for each connection. If one crashes, the others live on. That's why big installations put a "connection pooler" in front of it.
> - **Smaller threads.** Go and, since version 21, Java have threads that don't belong to the kernel. The program looks like the obvious server, and underneath, something like our runtime does its work.

## Exercises

1. Start the server with threads (`cd runtime/bench && cargo run --release --bin threads`). It prints its port. Connect with `nc 127.0.0.1 PORT`, and look with `ps -L -p $(pgrep -x threads)`. What happens with each new connection?
2. `ulimit -n` shows how many files a process may have open. What does it say on your machine, and what does that mean for our 10,000?
3. When would you choose threads today, although you know better now?

<details>
<summary><b>Solutions</b></summary>

1. One more line each time. When you end `nc`, it disappears.
2. Often 1,024. The server would stop there. `ulimit -n 100000` raises it for your shell, as far as the hard limit (`ulimit -Hn`) allows. What a server should do when it runs out of files comes in the [chapter about sockets](sockets.md).
3. With a small number of connections, or if each of them has a lot to compute. Threads are easier to write, to debug, and to understand, and Linux takes care that nobody waits too long.

</details>

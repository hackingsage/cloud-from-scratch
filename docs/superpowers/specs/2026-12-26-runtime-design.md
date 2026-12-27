# Project 3, the async runtime: design

Status: approved by Arul on 2026-12-27, with approach A.

Part of [A Cloud From Scratch](2026-12-26-cloud-from-scratch-design.md). Its rules for the repo, the book, dependencies and measurements apply here too.

## What and why

`runtime` is a Rust library that lets a few threads look after thousands of connections. In Rust, `async` and `.await` are part of the language, but
nothing in it runs them. That's the job of a runtime, and most people only know it as `#[tokio::main]`. It teaches what "waiting" really is, how a
waiting task gets woken, and how threads share work without losing any.

**Decided by Arul:** an async runtime, in Rust, as project 3. The rest is Claude's proposal.

### Goals

- A real server that we didn't write runs on it: `hyper`, an HTTP library that lets you bring your own runtime. `curl` talks to it.
- No wakeup is ever lost. A task that's forgotten looks like a program that hangs once a week, so we search for this systematically.
- Projects 4 and 5 can build on it: the network stack needs to wait for any file descriptor, and the storage engine needs slow work off the main threads.

### Non-goals

- Replacing Tokio, or running libraries that are written for Tokio only.
- `io_uring` as a second way to wait. It's one measured comparison in the book.
- UDP, Unix sockets, TLS, child processes, signals, and files that are really asynchronous. Files go to a pool of threads.
- Any system but Linux.

### What would make it a failure

- A task that never runs again although its data has arrived.
- It uses processor time while nothing happens.
- One task that panics takes the others down.
- Safe code that uses the library can cause a memory error.

## Approaches

| | Trade-off | |
|---|---|---|
| A. By hand, on the standard library and `libc` | Tasks, queues, timers and `epoll` are ours. The most to learn, and the most to get wrong, so it needs the strictest tests | **Picked by Arul** |
| B. The scheduler by hand, libraries for `epoll` and the queues (`polling`, `crossbeam-deque`) | Less code. But the lost wakeups are exactly where these parts meet, and half of that would be somebody else's | |
| C. One thread per processor with `io_uring`, nothing shared | Modern and fast for some servers. But no work stealing, and further away from Tokio, which you'd meet in a job | |

## What it looks like

```rust
use runtime::{net::TcpListener, sleep, spawn, timeout};

fn main() -> std::io::Result<()> {
    runtime::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:8080")?;
        loop {
            let (mut socket, _) = listener.accept().await?;
            spawn(async move {
                let mut buffer = [0; 1024];
                while let Ok(Ok(n @ 1..)) = timeout(Duration::from_secs(10), socket.read(&mut buffer)).await {
                    if socket.write_all(&buffer[..n]).await.is_err() {
                        return;
                    }
                }
            });
        }
    })
}
```

| Part | |
|---|---|
| `block_on`, `Builder` | start it, and choose the number of threads |
| `spawn`, `JoinHandle` | a new task; wait for its result, or `abort` it |
| `sleep`, `timeout` | time |
| `net::TcpListener`, `net::TcpStream` | sockets |
| `Async<T>` | wait for any file descriptor, such as the network card of project 4 |
| `unblock` | slow or blocking work, on threads of its own |
| `channel`, `race` | send values between tasks; wait for the first of two |

## How it works

```mermaid
flowchart LR
    S["spawn"] --> Q["queues of ready tasks"]
    Q --> W["worker threads: poll the task"]
    W -- "not ready yet" --> R["the task waits: for a socket or a time"]
    R -- "epoll or a timer calls its waker" --> Q
```

- **A task** is a future on the heap with a small state: idle, ready, running, woken while running, done. The step from "running" to "idle" is where wakeups get lost, and the state
  "woken while running" is the cure.
- **Queues:** each worker has its own of a fixed size, which others may steal half of. A shared one takes what comes from outside, and what doesn't fit. Every worker looks into the shared one regularly, or
  its tasks could wait forever.
- **Sleeping:** a worker that finds nothing goes to sleep. One of them sleeps in `epoll_wait`, until the next timer at the latest, and the others on a lock. Before it sleeps, it looks once more. Without that, work could arrive in between.
- **Sockets** are registered with `epoll` once, "edge-triggered": Linux only tells us about changes. So after each "not ready", we remember who wants to know, and look again before we believe it.
- **Timers** are in one sorted structure. That's a limit on purpose with a `shortcut:` mark. Tokio's wheel is explained in the last chapter.
- **Fairness:** a task that always has data would never let go. So each has a budget of operations, and then goes to the back of the queue.
- **Cancelling** means dropping the future. A socket or timer that was waiting must take back its registration.
- **A panic** ends its task, and whoever waits for it gets an error.
- **The end:** when `block_on` returns, all tasks are dropped and all threads have ended.

Dependency: `libc`. Only for tests, examples and measurements: `loom`, `hyper`, `tokio`.

The book gets there in steps, as with the allocator. First comes `simple.rs`: one thread and one queue in about 200 lines. It stays in the repo, and shows where it isn't enough.

## Tests

- **Every order:** `loom` runs a small piece of code in all orders that the threads can take, within limits. We use it for the task's state, the stealing queue, and falling asleep. It has blind spots
  (it treats `SeqCst` accesses as weaker ones, and doesn't try every reordering), so the next three are needed too.
- **Under load:** ThreadSanitizer, and hours of random tasks that spawn, wake, abort and steal, with fixed seeds. At the end, every task must have run and been dropped exactly once.
- **Memory:** Miri checks the unsafe parts for forbidden accesses.
- **Real programs:** `hyper` on our runtime, with `curl` as the client: large files, thousands of connections that stay open, clients that hang up in the middle or send one byte per second.
- **With project 1 and 2:** the server also runs on `liballoc.so`.
- **Quiet:** with 1,000 idle connections, the processor time over ten seconds must be close to zero.
- **Planted mistakes**, as before: for example forgetting "woken while running", not looking again before sleeping, or leaving a timer behind when its task is dropped. The right test must catch each one.

**Measured**, next to Tokio, and to one thread for each connection: requests per second and the slowest 1% of answers with 10, 1,000 and 10,000 connections, memory for each connection, and the cost of a `spawn` and a wakeup.
The same client measures all of them. The book says where ours loses.

## Chapters

1. What Waiting Costs: a thread for each connection, measured, and `epoll`
2. A Future by Hand: what `.await` turns into, and why `Pin` exists
3. Who Wakes Me? Wakers, a first executor, and a wakeup that gets lost
4. Sockets: `epoll`, edges, and reading until there's nothing left
5. Time: timers, timeouts, and what cancelling really means
6. Many Threads: work stealing, falling asleep, and trying every order
7. Real Programs: `hyper`, panics, blocking work, and what it costs next to Tokio and `io_uring`
8. The Real One: Tokio, a first contribution, and interview questions

**The Real One is Tokio**, as planned. It's what most Rust servers run on. From June to December 2026, it merged 422 changes, and many of the latest are small ones from outside, for example in its documentation. It has issues marked
`E-help-wanted`, though many of those are old or hard. The chapter gives `loom` and `polling` as smaller doors.

## What we checked on 2026-12-26

- `hyper` 1.13 asks for its sockets, timers and tasks through interfaces that anybody can fill. It does use Tokio's package, so that will be compiled for the example. The test must make sure that Tokio's
  *runtime* isn't running there.
- `loom` 0.7.3 is from November 2026, and lists its own blind spots, see above.
- **Not checked, because the Fedora VM didn't answer:** whether `io_uring` is allowed there, how many open files a program may have (10,000 connections need more than 20,000 if client and server share a machine), and whether Miri runs there. Those are the
  first steps of the plan. If one fails, that number or check gets smaller, and the book says so.

## Done when

- Everything above works, and all tests pass in the VM and in an Ubuntu 24.04 container.
- The eight chapters are written, their commands and exercises were tried, and the links check out.
- The numbers come from this laptop, next to Tokio's.
- An independent review is done, and its important findings are fixed.

## Needed from Arul

Approval of this design, a running Fedora VM, and a yes before it's pushed. If Miri needs Rust's nightly version, Claude asks before installing it.

## Left to the builder

File layout, queue sizes, the budget for each task, the number of blocking threads, the exact names of functions, and the test programs.

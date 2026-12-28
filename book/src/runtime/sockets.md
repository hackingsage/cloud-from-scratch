# Sockets

> **Source:** `runtime/src/reactor.rs`, `runtime/src/net.rs` · **You'll learn:** how to wait for thousands of sockets with one system call, what an *edge* is, how not to miss one, and how to save half of the reads.

`simple.rs` tells `epoll` each time what it wants to wait for: this socket, for reading, once. That's one more system call for each wait. With 10,000 connections and thousands of answers per second, it adds up.

`epoll` can also work differently. You register a socket **once**, for everything, and Linux tells you whenever something *changes*. That's called **edge-triggered**. The other way, where Linux says "there's still something to read" as long as it's true, is called level-triggered.

> [!IMPORTANT]
> **Pause and predict**
>
> 3,000 bytes arrive, and Linux tells us. We read 1,000 of them, and then wait for the next message from `epoll`. What happens?

We wait forever. For Linux, nothing has changed: there were bytes before, and there still are. So the first rule is: **keep reading until Linux says "it would block"**. Only then is there a next edge to wait for.

## The gap again

You know the pattern from the last chapter. The task tries to read and gets "would block". It stores its waker. But what if the bytes arrive exactly in between? The news comes, finds no waker, and is gone.

"Announce yourself, then look again" would work here too, but it would cost a second read each time. There's something cheaper. We *count* the news:

```rust
{{#include ../../../runtime/src/reactor.rs:poll_file}}
```

Remember the number, try, and take the lock. If the number is still the same, nothing has happened since before our try, and we can store the waker. Otherwise, we try again. Whoever brings news takes the same lock, so there's no gap left.

The other side is here. `something_new` increases the number and takes all the wakers:

```rust
{{#include ../../../runtime/src/reactor.rs:wait}}
```

> [!TIP]
> **Try it**
>
> The tests know this mistake. Plant it, and watch one byte get lost:
>
> ```bash
> git apply tests/planted/news-ignored.patch     # in the folder runtime
> cargo test --test sockets edge_between
> git apply -R tests/planted/news-ignored.patch
> ```
>
> `edge_between_try_and_wait` sends single bytes there and back, 100,000 times. Without the number, it hangs.

## Half of the reads for free

When I measured our runtime next to Tokio for the first time, Tokio answered half as many questions again as ours in the same time. Where did we lose that?

`strace -c` counts system calls, and showed it. For each question, we did three: a read that brought the question, a write with the answer, and another read that only said "would block". That last one has no use. If a read returns 64 bytes although there was space for 4,096, then *the socket is empty*. We needn't ask to know that.

So `was_all` in the code above tells whether a result means "that was all". Then we remember `nothing`, and the next `poll` goes to sleep without trying. After this change, ours was as fast as Tokio.

```rust
{{#include ../../../runtime/src/net.rs:was_all}}
```

And the 2 GiB? I didn't know about that. I looked up afterwards how Tokio does it, and found the same trick, together with a change that was only nine days old: *"io: keep readiness after capped reads"*. Linux moves at most 2 GiB with one call. A read of exactly that size stops because of Linux, and not because the socket is empty. Then "wait for news" can mean forever. Somebody had just found this in Tokio, and I had just built the same mistake into ours. [Chapter 8](the-real-one.md) shows the change.

(There's a second exception, older than most of us: TCP can mark a byte as "urgent", and a read stops in front of it, whatever comes behind. Tokio ignores that, and so do we. It's a `shortcut:` in the code.)

> [!WARNING]
> **Common mistake: the end that comes together with the data**
>
> Somebody sends "bye" and hangs up. Linux tells us about *both at once*, before we read. We read 3 bytes, less than there was space for, and remember: "nothing there, wait for news". But there won't be any more news. The end was already announced.
>
> So once the other side has hung up, we always try: that's `over`. I wrote the test before the change this time, because it was easy to see coming. In a real program, you'd find it as a connection that never closes, once in a while.

## Who is it for?

`epoll` lets us attach a number to each file, and gives it back with each message. The obvious choice is the file descriptor. `simple.rs` does that.

> [!IMPORTANT]
> **Pause and predict**
>
> Connection 7 is closed. A new one is accepted, and Linux gives it the smallest free number: 7. What can go wrong, if a message about the old one is still on its way?

The new one gets news that isn't meant for it. Here it would only cause a needless try. In other programs, this mistake has mixed up the data of two users. Our numbers are never used twice, so late news finds nobody.

And `Async` takes the file out of `epoll` *before* it closes it. That looks unnecessary, because Linux does it by itself. But only when the *last copy* of the file is closed. If somebody has made a copy (`try_clone`, or a child process), `epoll` goes on telling us about a file that we don't have any more.

## Connecting

```rust
{{#include ../../../runtime/src/net.rs:connect}}
```

`connect` takes as long as the way there and back, so it mustn't block either. Linux says "in progress", and the socket becomes *writable* when it's done, or when it has failed. Which of the two, we have to ask. The standard library has no `connect` that doesn't wait, so `sys.rs` makes the system call itself.

## No more files

Every process may only have a certain number of open files, often 1,024. What does your server do when they run out?

`accept` fails. The connection stays in the queue, so the next `accept` fails as well, at once, and the next. A loop that only prints the error now uses a whole processor to do nothing, exactly when the server has the most work. Look at the end of `examples/echo.rs`: after an error it sleeps for 100 milliseconds. Meanwhile, others may hang up. The test `out_of_files` allows a server only 64 files, and checks both: that it's quiet, and that it serves again afterwards.

> [!NOTE]
> **What could be different**
>
> - **Level-triggered**, and take the socket out while nobody wants to read. It's simpler, and harder to get wrong. Go used edges from the start, and libuv, which is inside of Node.js, uses levels.
> - **`io_uring`** turns it around: instead of "tell me when I can read", you say "read, and tell me when it's done". Many wishes go to Linux with a single system call. [Chapter 7](real-programs.md) measures it. The price is that Linux writes into your buffer at some moment, so you mustn't free it if you change your mind. With Rust's futures, which can be dropped at any time, that's surprisingly hard.

## Exercises

1. Why does `poll_file` not read `news` *after* trying?
2. `EPOLLHUP` means that the connection is completely gone. Why do we wake those who want to *write*, too?
3. Two tasks wait in `accept` on the same listener, and one connection arrives. What happens with our code?

<details>
<summary><b>Solutions</b></summary>

1. Then bytes that arrive between the try and reading the number would already be counted. The number would look unchanged when we store the waker, and we'd sleep over them.
2. They must find out that it makes no sense any more. If they try, they get an error. If nobody wakes them, they wait forever for space in a buffer that nobody empties.
3. Both are woken, and both try. One gets the connection, and the other one "would block", and waits again. That's a bit of wasted work, and it's called a *thundering herd* if it's not two but a thousand.

</details>

# A Future by Hand

> **Source:** `runtime/examples/by_hand.rs` · **You'll learn:** what the compiler makes of an `async fn`, why a future does nothing by itself, and why there's something as strange as `Pin`.

Here's a function that waits twice:

```rust
{{#include ../../../runtime/examples/by_hand.rs:async}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> What does `let future = twice("nobody");` print?

Nothing at all. Try it:

```bash
cd runtime
cargo run --example by_hand
```

```text
we have a future of 88 bytes, and nothing has happened
async: begins
async: in the middle
5
by hand: begins
by hand: in the middle
7
by hand: 72 bytes
```

Calling an `async fn` doesn't run it. It only builds a value, here one of 88 bytes, that *could* run. In JavaScript or C#, such a function starts at once. In Rust, somebody has to ask.

## One question

A **future** has a single function:

```rust,ignore
trait Future {
    type Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output>;
}
```

`poll` means: "go on as far as you can". There are two answers. `Ready(value)` is the end. `Pending` means "I have to wait for something", and then `poll` *returns*. The thread is free again and can poll another future. That's the whole trick, and everything else in this part follows from it.

But if the function has returned, where are its local variables? And how does it know where to go on?

## The same, by hand

A normal function keeps both on the stack, and the stack is gone after the return. So a future must carry them along itself. For each place where it can stop, it needs a state, with everything that's still needed after it:

```rust
{{#include ../../../runtime/examples/by_hand.rs:by_hand}}
```

Read it twice, it's worth it. The `loop` goes from state to state until one of them has to wait. `Start` has only the name. `First` and `Second` also have a timer. After `Done`, nobody may ask again.

The compiler makes exactly such an enum from your `async fn`, with one state for each `.await`. It's called a **state machine**. That's also why a future has a size that's known when you compile: it's as large as its largest state. Ours needs 72 bytes and the compiler's 88. It isn't always as thrifty as a person.

> [!TIP]
> **Try it**
>
> Put `let buffer = [0u8; 10_000];` at the beginning of `twice`, and use it after the last `.await`. How large is the future now? And if you use it only before the first one?

This is a real problem in large programs. A buffer that lives across an `.await` is part of the future, and so of every connection. With 10,000 connections, 10 KB become 100 MB.

## Why `Pin` exists

Look at this one:

```rust,ignore
async fn read_first(socket: &TcpStream) -> u8 {
    let mut buffer = [0; 100];
    let part = &mut buffer[..10];
    socket.read(part).await;
    part[0]
}
```

> [!IMPORTANT]
> **Pause and predict**
>
> `buffer` and `part` are both needed after the `.await`. So both are in the same state of the enum. What happens if somebody now moves this future to another place in memory, for example into a `Vec`?

`part` is a pointer to `buffer`, so the future points *into itself*. After a move, `part` would still point to the old place. In normal Rust, the borrow checker makes sure that you can't move something that's borrowed. But here, the borrower and the owner sit in the same value.

`Pin` is the promise: **from now on, this will not be moved until it's dropped**. `poll` demands it. Before the first `poll`, nothing points anywhere yet, so moving is fine. That's why you can return a future, put it into a `Vec`, and send it to another thread, as long as it hasn't begun.

You rarely meet `Pin` when you use futures, but always when you run them. There are two ways to keep the promise:

- `Box::pin(future)` puts it on the heap. The box may move, and the future stays where it is. `simple.rs` does that.
- `pin!(future)` keeps it on the stack, and takes the name away from you, so that you can't move it any more. `block_on` and `timeout` do that.

Our `Twice` has no pointers into itself, so it may be moved at any time. Rust calls that `Unpin`, and finds out by itself. That's why `Pin::new(first)` is allowed in there, without any `unsafe`.

> [!WARNING]
> **Common mistake: "async makes my program parallel"**
>
> `a().await; b().await;` runs one after the other, like normal functions. Nothing begins before it's polled. To have both at once, somebody must poll both: `race`, or two tasks with `spawn`. And neither helps if one of them computes for a second, because it doesn't give the thread back.

> [!NOTE]
> **What could be different**
>
> - **Every task has a stack of its own**, and the runtime switches between stacks. Go does that. Then no function needs a colour ("async" or not), and nothing must be pinned. But each stack needs memory, at least 2 KB in Go, and must be able to grow.
> - **Callbacks**: "when it's done, call this function". That's how it began, in C and in JavaScript. It works, but nobody likes to read it.

## Exercises

1. Write a future by hand that says `Pending` three times and then `Ready`. What must it do before it says `Pending`, so that it's asked again? (The next chapter explains it. Guess first.)
2. In `Twice`, what would go wrong if we wrote `return Poll::Pending` directly after setting the state to `First`, without polling the timer?
3. Why does `size_of_val(&future)` not grow if you call another `async fn` in a loop, a thousand times?

<details>
<summary><b>Solutions</b></summary>

1. `cx.waker().wake_by_ref()`. Otherwise it's never asked again, and the program hangs. Our `yield_now` in `turns.rs` does exactly that, once.
2. The timer never hears that we're waiting for it. Nobody will wake us. A future only starts its work when it's polled for the first time.
3. The state of the inner future is inside of the outer one, and there's only one of them at a time. After each round, the same space is used again. That's different with recursion: an `async fn` that calls itself would have to contain itself, and the compiler demands a `Box`.

</details>

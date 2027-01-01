# A Real Server

> **Source:** `net/src/stack.rs`, `net/src/host.rs`, `net/bench/` · **You'll learn:** how to find the right connection among thousands, how a TCP without I/O gets onto a network card, how `hyper` runs on it, and how far we are from Linux.

Until now, we've had one connection. A server has thousands. So who gets a segment that arrives?

## Whose is it?

Four numbers make a connection: both addresses and both ports. That's why ten thousand people can be connected to port 80 at the same time. *They* are all different.

```rust
{{#include ../../../net/src/host.rs:tcp_in}}
```

If nobody knows the four numbers, there are three possibilities. It's a hello for somebody who listens: a new connection. It's a reset: ignore it. Everything else gets a reset, "there's no such connection".

> [!IMPORTANT]
> **Pause and predict**
>
> Why is a reset never answered with a reset?

Because the other side might do the same. Two machines that don't know each other would tell each other so, as fast as the line allows, forever. There's a rule for all such protocols: *never answer an error with an error.*

## Everybody gets a turn

```rust
{{#include ../../../net/src/host.rs:frame_out}}
```

One segment from a connection, and then it goes to the back of the line. Otherwise, somebody with a large download would keep all the others waiting. And there are limits for everything: 128 half-open connections for each port, 4,096 in all, 256 KiB for each direction. A test sends 100,000 hellos from other addresses, and those who are connected don't notice.

## Onto the card

The core of our stack is a `Host`: frames go in, frames come out, and it says when it wants to be asked again. It never reads, never waits, and never looks at a clock. So now somebody must do that. On the runtime from Part III, it's a single task:

```rust
{{#include ../../../net/src/stack.rs:driver}}
```

Read what has arrived, give it to the host, take what it wants to send, and wake those who've been waiting for data. Then sleep until one of three things happens: the card has something, the clock says so, or a program has written something. For the third one, `read` and `write` go through here:

```rust
{{#include ../../../net/src/stack.rs:act}}
```

> [!IMPORTANT]
> **Pause and predict**
>
> Imagine we forgot `task.wake()` in there. A program writes an answer, and nobody tells the task that owns the card. What would you see?

You'd think: nothing works. That's what I thought, too, and planted this mistake. **All tests were green.** The bytes lay there until the next timer woke the task for some other reason, 40 milliseconds later. Then they went out. Everything worked, only slowly. Now there's a test that asks a hundred questions and looks at the clock.

It's the most unpleasant kind of mistake: the machinery that repairs losses also repairs your bugs, and hides them.

## `hyper` on top

`hyper` only wants to know how to read and how to write. You know that from Part III:

```rust
{{#include ../../../net/examples/hyper_on_net/io.rs:io}}
```

```bash
./net-shell
cargo run --release --example hyper_on_net &
curl http://10.7.0.2/
```

```text
Hello from a TCP made by hand.
```

It's just a line of text. But think of what's below it. A web server that somebody else wrote, on our runtime, on our TCP, on our IP, on a card that doesn't exist. And on the other side, `curl` and Linux, which don't notice anything.

They really don't. `tests/linux.rs` has 21 tests with Linux on the other side. 100 MB arrive with every byte right. A hundred `curl`s at once. Clients that are killed in the middle, and some that never read. And with `tc netem`, all of that with lost, doubled, damaged and reordered packets. In one of them, `tcpdump` reads along, and must not find a single wrong checksum in a whole download.

## Next to the others

Five rounds in random order, medians, in a Fedora VM on a Core Ultra 9 185H. The client is always Linux, and checks every byte. Ours and smoltcp are behind the same virtual card. Linux can't stand behind that one, so it gets a pair of virtual cables. "Loss" is in both directions, and the delay is there and back. MiB per second:

| | Ours | `smoltcp` | `simple.rs` | Linux | Linux with shortcuts |
|---|---|---|---|---|---|
| No loss | **657** | 445 | 28 | 1,710 | 7,868 |
| 1% loss | **7.3** | 0.39 | 0.33 | 451 | 287 |
| 5% loss | **0.55** | 0.04 | 0.07 | 10.1 | 7.9 |
| No loss, 20 ms | 12.1 | 11.9 | 0.07 | 75 | 183 |
| 1% loss, 20 ms | **0.80** | 0.09 | 0.05 | 1.0 | 1.3 |
| 5% loss, 20 ms | **0.22** | 0.04 | 0.04 | 0.36 | 0.40 |

Linux wins, by far. Where does it get that from?

- **Without loss:** "shortcuts" means that Linux hands over up to 64 KB at once, as one huge segment. The card is supposed to cut it up, and here nobody ever does. Our card takes one frame for each system call, and that's nearly all of our time.
- **With 20 ms:** 12 MiB per second is exactly 256 KiB for each round trip. That's our window, and we said so in [chapter 4](stream.md). Linux lets its window grow to several megabytes.
- **With loss:** Linux's receiver tells its sender exactly which pieces are missing (SACK), so it can fill all gaps in one round trip. We fill one gap for each.

> [!IMPORTANT]
> **Pause and predict**
>
> With 1% loss and no delay, we lose 99% of our speed, from 657 down to 7.3. Yet we find most losses without the clock. So where does the time go?

*Most*, but not all. If the piece that we send again gets lost, too, or if there aren't enough segments behind it, only the clock helps. And it waits for at least 200 milliseconds, and twice as long each time when that isn't enough. At full speed, 200 milliseconds are the time for 130 megabytes. A handful of such pauses in a second, and nothing else matters any more.

Before the repair in [chapter 5](loss.md), it was 12.5. The most likely reason (I haven't measured it alone): my first version forgot the doubled time too early, and on this line, where a round trip takes no time at all, that was even good. On a line that becomes slower, it was a disaster. The right rule costs something in the easy case.

For small questions, we're not the fastest:

| Microseconds, median | Ours | `smoltcp` | Linux |
|---|---|---|---|
| 64 bytes there and back | 42 | **33** | 33 |
| Open, ask for a byte, close | 172 | **72** | 153 |

In ours, a segment goes to the task that owns the card. It wakes the task of the connection, often on another processor. That one writes, and wakes the first one again. smoltcp does everything in one loop, on one thread. With one thread instead of four, ours needs 35 and 149 (`book/data/net-one-thread.txt`). So that explains the first line, but only a part of the second one. I haven't found the rest.

> [!WARNING]
> **Common mistake: reading such a table as a ranking**
>
> smoltcp is made for devices with a few kilobytes of memory, without an operating system, and it doesn't even need an allocator. Its authors chose small over fast in many places. That it keeps up here at all is remarkable. A number only means something together with the question "for what?"

> [!NOTE]
> **What could be different**
>
> - **The whole network in the program**, without the kernel in between, for speed. That's what DPDK and some databases do. They take the card away from Linux and ask it in an endless loop.
> - **In the kernel**, as in every normal system. Then all programs share one TCP, and a crash of one program doesn't leave the other side in the dark: the kernel says goodbye for it.
> - **TCP in user space for one program** exists too: gVisor, which isolates containers, has its own in Go. And QUIC is exactly that by design.

## Exercises

1. Two `curl`s from the same machine load the same page at the same moment. Which of the four numbers is different?
2. In `net-shell`, start a web server on Linux's side with `python3 -m http.server --bind 10.7.0.1 8000`, and fetch a file from it with `cargo run --release --example download -- /NAME`. Why does the example call `finish` at the end?
3. Look at the driver: what would happen if it had no limit of 64 frames for each round?

<details>
<summary><b>Solutions</b></summary>

1. The port on `curl`'s side. The system chooses another one for each connection. With one address and one server, that's enough for about 28,000 connections at once on Linux, with its usual settings.
2. With a TCP in the kernel, a program can end, and the kernel takes care of the rest. Ours lives inside of the program. If that ends, everything ends: whatever wasn't confirmed is lost, and so is our goodbye. `finish` waits until all is said.
3. As long as frames arrive as fast as we read them, it would never get to sending, or to anything else on this thread. You know that from the budget in Part III.

</details>

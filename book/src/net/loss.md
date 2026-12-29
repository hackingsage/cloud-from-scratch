# When Nothing Comes Back

> **Source:** `net/src/timing.rs`, `net/src/connection.rs`, `net/tests/common/world.rs` · **You'll learn:** how long to wait before you send again, how to find a loss without waiting at all, and how to test a bad network a million times in two minutes.

You've sent a segment, and there's no confirmation. Is the segment lost? Or the confirmation? Or is it just slow? You can't know. You can only send again. The question is: when?

> [!IMPORTANT]
> **Pause and predict**
>
> What goes wrong if you wait too short? And if you wait too long?

Too long: the program stands still for no reason. Too short is worse. The network is slow because it's *full*, and now everybody sends everything twice. In October 1986, the internet collapsed from that. The line between two buildings in Berkeley went from 32,000 bits per second down to 40.

## Measure it

So we measure how long a confirmation usually takes, and how much that varies. Then we wait for the average, and four times the variation (RFC 6298, from an idea of Van Jacobson after the collapse):

```rust
{{#include ../../../net/src/timing.rs:measured}}
```

New values change the average only a little, so a single strange one doesn't do much harm. And each time when nothing comes, we wait **twice as long**. If the network is too full, everybody steps back like this, and it recovers.

There's a trap in "measure". We send a segment, nothing comes, we send it again, and *then* there's a confirmation. For which of the two?

> [!IMPORTANT]
> **Pause and predict**
>
> Suppose you always take the second one. The first one wasn't lost at all, only slow: its confirmation arrives a millisecond after you've sent the second one. What do you learn?

"A round trip takes one millisecond." So next time, you wait far too short, and send everything twice, and learn the same again. The way out is simple: whatever was sent twice isn't measured (Karn's algorithm).

## Without waiting at all

The clock is the last resort, because it's slow. At least 200 milliseconds, on a line where a round trip takes one. There's something better. Look at what the receiver says if number 3 of 10 segments is lost:

```text
everything before 3
everything before 3     (that was 4)
everything before 3     (that was 5)
everything before 3     (that was 6)
```

It confirms the same number again and again. Each time means: "something has arrived, but not what I need". One or two of these can also mean that a segment was overtaken. After **three**, we don't wait any longer:

```rust
{{#include ../../../net/src/connection.rs:confirmation}}
```

That's *fast retransmit*, and with it, a single loss costs one round trip. The clock is only needed if the *last* segment of a group is lost. Then nothing arrives after it that could cause a confirmation.

> [!WARNING]
> **Common mistake: answering everything at once**
>
> If ten segments arrive in one go, it's tempting to answer once, for all of them. I did that, and it's right for ten good ones. But if the first is missing, the sender gets *one* equal confirmation instead of nine. It never counts to three, and waits for its clock. Everything worked, and was 200 milliseconds slower after each loss. Now each segment out of order gets its own answer.

## When the time is over

```rust
{{#include ../../../net/src/connection.rs:clock}}
```

Begin again at the first byte that isn't confirmed, and double the waiting time. After ten attempts, we give up, and the program gets an error. With doubling, that's nearly four minutes. That's why programs seem to "hang" for so long when somebody pulls the cable, and why you should put a `timeout` around everything that matters to you.

If *nothing* is under way, we don't even notice. A connection on which nobody talks looks the same as one whose other side burned down.

## A bad network in memory

How do you test all of that? You could lose packets on a real network. `tc netem` does it, and our tests against Linux use it, with up to 20% loss. But that takes real time, and it never happens the same way twice.

Remember that a `Connection` has no card and no clock. It gets segments and the time, and says what it wants to send, and when it wants to be asked again. So we can build a **world** around two of them:

```rust
{{#include ../../../net/tests/common/world.rs:run}}
```

Nothing is waited for. If the next event is 60 seconds away, we simply say that it's 60 seconds later. All decisions come from dice with a seed, so a mistake in seed 40 is there again tomorrow, at exactly the same place.

`tests/bad_network.rs` puts two random programs on top: they write and read in pieces of any size, take breaks, close early, or don't read for a minute. Below, the network loses, doubles, damages and mixes up. Sometimes somebody pulls the cable.

```text
1000000 networks from 1000: 993951 good ends, 5336 broken off, 713 given up, 25965592139 bytes in 17175 simulated hours
```

That's nearly two years of bad connections, in two minutes of real time. "Broken off" are those where a program did it on purpose. "Given up" are those where the cable was out, and then ten attempts in a row got lost, too.

And it was worth it. In the first run, among the first hundred seeds, it found two mistakes that all my hand-written tests had missed. You know one of them already from [chapter 3](hello.md).

> [!TIP]
> **Try it**
>
> ```bash
> BAD_NETWORK_SEEDS=100000 cargo test --release --test bad_network -- --nocapture
> git apply tests/planted/missing-piece-refused.patch
> cargo test --release --test bad_network
> git apply -R tests/planted/missing-piece-refused.patch
> ```

> [!NOTE]
> **What could be different**
>
> - **Timestamps.** Both sides put the time into each segment, and get it back. Then you can measure what was sent twice, too. We don't offer that, and I've seen what it costs: with 20% loss, *Linux* sometimes needed more than a minute to send us 100 KB. After a loss it couldn't measure any more, and kept its doubled waiting time. I saw it wait for five seconds between two attempts. Our own side needed 1 to 21 seconds for the same.
> - **Time instead of counting.** Newer systems (RACK) don't count to three. They say: "something that I sent *later* was confirmed a while ago, so this one is lost". That also works if packets are often mixed up.

## Exercises

1. The average is 100 ms, and never varies. How long do we wait? And why is there a lower limit of 200 ms at all?
2. Why does it say "nothing will ever happen again" in `world.rs`, and why is that useful?
3. The confirmations get lost, and not the data: every second one. How much has to be sent again?

<details>
<summary><b>Solutions</b></summary>

1. The variation goes towards 0, so 100 ms, and with the limit 200. The receiver may wait up to 40 ms with a confirmation (Linux sometimes 200), in the hope that something comes along. Without the lower limit, that would look like a loss.
2. No segment is on its way, and no side has set an alarm. So nothing can ever change: a deadlock. In a real test, you'd only see that it hangs, and after a minute you'd wonder whether it's just slow. Here it's an error at once.
3. Nothing. "Everything before N" includes all earlier confirmations. The next one that arrives makes up for the lost one. The test `lost_confirmations` checks it.

</details>

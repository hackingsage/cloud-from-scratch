# When Nothing Comes Back

> **Source:** `net/src/timing.rs`, `net/src/connection.rs`, `net/tests/common/world.rs` · **You'll learn:** how long to wait before you send again, how to find a loss without waiting at all, and how to test a bad network a million times in three minutes, and what that doesn't prove.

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

"A round trip takes one millisecond." So next time, you wait far too short, and send everything twice, and learn the same again. The way out is simple: whatever was sent twice isn't measured.

That's only half of it, though, and the other half is easy to forget. I did. Suppose the way really becomes longer: your phone goes from Wi-Fi to a slow mobile network, and a round trip takes 600 milliseconds now. We wait for 200. So everything is sent twice, and *nothing is ever measured again*. My version also threw away the doubled time with each new confirmation, so it went on flooding the slow network forever. In a test of 60 seconds, 435 KB arrived. So: **keep the doubled time until something that was sent only once has been measured.** With that, it was 6.9 MB. Both halves together are called *Karn's algorithm*.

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

How do you test all of that? You could lose packets on a real network. `tc netem` does it, and our tests against Linux use it, with up to 10% loss. But that takes real time, and it never happens the same way twice.

Remember that a `Connection` has no card and no clock. It gets segments and the time, and says what it wants to send, and when it wants to be asked again. So we can build a **world** around two of them:

```rust
{{#include ../../../net/tests/common/world.rs:run}}
```

Nothing is waited for. If the next event is 60 seconds away, we simply say that it's 60 seconds later. All decisions come from dice with a seed, so a mistake in seed 40 is there again tomorrow, at exactly the same place.

`tests/bad_network.rs` puts two random programs on top: they write and read in pieces of any size, take breaks, close early, or don't read for a minute. Below, the network loses, doubles, damages and mixes up. Sometimes somebody pulls the cable.

```text
1000000 networks from 50000000: 993972 good ends, 5308 broken off, 720 given up, 102329210333 bytes in 18631 simulated hours
```

That's two years of bad connections, in three minutes of real time. "Broken off" are those where a program did it on purpose. "Given up" are those where the cable was out, and then ten attempts in a row got lost, too.

And it was worth it. In the first run, among the first hundred seeds, it found two mistakes that all my hand-written tests had missed. You know one of them already from [chapter 3](hello.md).

## What a million networks didn't find

After a million good runs, I was sure. Then somebody else read the code, and found a connection that stood still for half an hour **on a perfect network**. Both sides had sent so much that neither had space left. Then one of them read everything, and got... almost nothing.

You know the first half of the reason: that one byte too much. Here's the second. A segment whose number is too high is thrown away, *with everything in it*. Also with "I've received your bytes", and "I have space again". Both sides were alive, both were talking, and neither listened to the other.

> [!IMPORTANT]
> **Pause and predict**
>
> Two random programs, a million times. Why didn't they ever do this?

They sent at most 256 KiB, and that's exactly what fits. So the space never ran out on both sides. And even if it had: my only time limit was five simulated *hours*. Half an hour on a perfect network didn't look like a mistake to anybody.

So now, some programs send much more, and some write everything before they read anything, as many real ones do. And if nothing gets lost, there's a strict limit. With that, the test found the bug within 500 runs. Then I fixed it, and it found *another two* with the same effect, which nobody had seen:

- The segment that fills a gap has a lower number than those behind it. I took it for an old one, and ignored what it said about space.
- When we sent a lost segment again, we filled it up to its full size, even if they had allowed less.

Look for both in `confirmation` above and in `choose` in the [next chapter](pace.md). Each is a single condition.

And then came the part that I like least. Everything was green, another million networks included, and a test against Linux failed once where it had no reason to. I ran it 400 times. In 20 of them, our side stopped sending, forever. **My own repair had done that.** If everything that had to be sent again was confirmed in the meantime, it said "I have nothing to send", and forgot that there was something *new*.

The random test was blind again, in a new way. The world above asks both sides all the time: "and now?" A real program believes a "nothing", and goes to sleep. So now the world checks that whoever says "nothing" also means it. In addition, its machines are sometimes busy and look up late. Since then, it finds this bug at once.

If a test fails once in a hundred runs, don't run it again and go on. Run it a hundred times.

> [!WARNING]
> **Common mistake: believing a large number**
>
> "A million random tests" sounds like proof. It only says: *in the cases that the dice can reach, nothing happened that the test would call a mistake.* So ask two questions of every random test. Which cases can it never produce? And what could go wrong without it noticing? The easiest way to an answer is to plant a mistake, and see whether it's found.

> [!TIP]
> **Try it**
>
> ```bash
> BAD_NETWORK_SEEDS=100000 cargo test --release --test bad_network -- --nocapture
> git apply tests/planted/forgets-the-rest-after-a-loss.patch
> cargo test --release --test bad_network
> git apply -R tests/planted/forgets-the-rest-after-a-loss.patch
> ```

> [!NOTE]
> **What could be different**
>
> - **Timestamps.** Both sides put the time into each segment, and get it back. Then you can measure what was sent twice, too. We don't offer that, and I've seen what it costs: with 20% loss, *Linux* sometimes needed more than a minute to send us 100 KB. After several losses in a row, nothing was sent only once, so it couldn't measure any more, and kept its doubled waiting time. I saw it wait for five seconds between two attempts. That isn't a mistake, it's Karn's second half, and ours does the same.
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

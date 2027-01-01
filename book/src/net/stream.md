# A Stream Out of Pieces

> **Source:** `net/src/simple.rs`, `net/src/buffers.rs`, `net/src/connection.rs` · **You'll learn:** a correct TCP in 190 lines, why it's so slow, how to sort what arrives in any order, and what a window is.

## One at a time

The simplest reliable way to send: send one piece, and wait until it's confirmed. Then the next one. If nothing comes back, send it again.

```rust
{{#include ../../../net/src/simple.rs:send}}
```

On the other side, take only what comes next, and throw everything else away:

```rust
{{#include ../../../net/src/simple.rs:arrived}}
```

That's a complete and correct TCP, in `simple.rs`. `curl` downloads a megabyte from it, with the right checksum, also if one packet in twenty gets lost.

```bash
./net-shell
cargo run --release --example simple_server &
curl -o /dev/null http://10.7.0.2/
```

> [!IMPORTANT]
> **Pause and predict**
>
> On our virtual card, a packet and its confirmation take a fraction of a millisecond. From Germany to the USA and back, it's about 100 milliseconds. How fast is this TCP then, with 1,460 bytes for each trip?

14,600 bytes per second, on any line, however expensive. I measured it with 20 milliseconds: **0.07 MiB per second**, on the same card on which it had made 26 before. The line isn't slow. We only wait nearly all the time.

## Many at a time

So we send many pieces before the first one is confirmed. How many? As many as the other side has space for. It tells us in every segment: "I have everything before number N, and space for W more bytes". That's the **window**.

The field for it has only 16 bits, so 65,535 bytes. In 1981, that was a lot. Today it's a joke, so both sides agree in their hello to shift the number to the left by some bits. We use 3, so our windows go up to 256 KiB.

## Any order

Now pieces arrive while an earlier one is missing. Throwing them away would be a waste, so we keep them:

```rust
{{#include ../../../net/src/buffers.rs:arrived}}
```

Nearly always, the first `if` is true, and there's nothing to do. Otherwise, this sorts the new piece in between the others:

```rust
{{#include ../../../net/src/buffers.rs:keep}}
```

They may overlap: when a sender sends again, it may cut the bytes into other pieces than the first time. The test sends six overlapping pieces in all 720 possible orders.

> [!IMPORTANT]
> **Pause and predict**
>
> Each piece needs memory of its own. An evil sender sends every second byte, thousands of them. So we keep at most 32 pieces, and refuse any more. What's wrong with that?

It's a deadlock, and I built it. We hold 32 pieces and wait for the first missing byte. It arrives. And the rule says: "we have 32 already, refuse it". It's sent again, and refused again, forever. *The one piece that would make space was the one that we didn't take.* So the rule has an exception now. If you have a limit somewhere, ask yourself what's needed to get below it again.

## Taking a segment in

```rust
{{#include ../../../net/src/connection.rs:receive}}
```

Cut off what we have already, and what we have no space for. Give the rest to the inbox. If the goodbye has come and nothing is missing before it, the stream is over.

That last condition is important. A FIN can arrive *before* missing data. If you believe it right away, the program thinks that it has everything.

## When there's no space

The program is slow, or it's asleep. Our buffer fills up, and the window that we announce gets smaller and smaller. At the end it's 0. The other side must stop. At some moment the program reads, there's space again, and we say so.

> [!IMPORTANT]
> **Pause and predict**
>
> That message is a segment without data. It gets lost. What happens now?

They wait for space. We wait for data. Both forever. If you've read Part III, you know it: **it's a lost wakeup**, only with a network in between. A segment with data would be sent again until it's confirmed. A confirmation isn't confirmed, or there would be no end to it.

So whoever waits for space must *ask*, now and then. The answer says how much space there is. It waits longer and longer between the questions, and never gives up as long as there's an answer. That's called a *zero window probe*.

But how do you ask, if there's no such thing as a question in TCP? You say something that's *wrong*, because everybody must answer that. I sent one byte more than allowed, as the oldest standard proposes. It worked, all tests were green, and it was a bug that you'll meet again in [the next chapter](loss.md): that byte has a number, and from then on, all our numbers were one too high for the other side. Linux sends an *old* number without any data. Now we do, too.

There's a second trap. A program reads 100 bytes, and we announce: space for 100 bytes! They send a segment with 100 bytes. With its 54 bytes of headers. And again. That's the *silly window syndrome*, and that's really its name. We only talk about new space if it's worth it:

```rust
{{#include ../../../net/src/connection.rs:announce}}
```

And a promise is never taken back. What's announced once may be on its way already.

> [!WARNING]
> **Common mistake: a test that a mistake can pass**
>
> I had a test for the silly window. It counted the segments of the *sender*. Then I planted the mistake, and the test was still green: our sender is polite, and waits for more on its own. The mistake is in the receiver, and it shows in the number of its announcements. Now the test counts both.

> [!NOTE]
> **What could be different**
>
> - **Tell the sender exactly what's missing.** Our confirmation only says "everything before N". With *selective acknowledgements* (SACK), it can add: "and from 5,000 to 9,000, too". All large systems have that. With several losses at once, it makes a big difference.
> - **Growing buffers.** Linux begins small and grows with the speed of the connection, up to several megabytes. For 100 milliseconds and a gigabit, you need 12 MB under way. With our 256 KiB, it would be 21 megabits.

## Exercises

1. Calculate the last sentence: why can't we be faster than 256 KiB for each round trip?
2. In `keep`, what happens with a piece that we have completely? Follow the loop.
3. Run `simple_server`, and look at `tcpdump -Z root -i cloud0 -n` while `curl` downloads. Then the same with `hyper_on_net` and `/bytes/1000000`. What's different?

<details>
<summary><b>Solutions</b></summary>

1. At most one window is under way. It takes a round trip until its first byte is confirmed and the next may go. 262,144 bytes in 0.1 seconds are 2.6 MB per second, or 21 megabits. It doesn't matter how fast the line is.
2. `touches` is true for the piece in which it lies. `known` is its whole length, `data` becomes empty, and the loop ends. Nothing was changed.
3. With the simple one, they take turns strictly: a segment, a confirmation, a segment. With the other one, groups of segments go out at once, and one confirmation covers several of them.

</details>

# The Real One: smoltcp

> **You'll learn:** to find the ideas of this part in a TCP that runs on tiny devices, and in Linux, what happened to a bug that we had in common, where a first contribution could fit, and how to talk about all this in an interview.

[smoltcp](https://github.com/smoltcp-rs/smoltcp) is a TCP/IP stack in Rust for devices without an operating system: sensors, keyboards, boards with a few hundred kilobytes of memory. It doesn't allocate anything by itself. And its connections are built like ours: state machines without I/O, which are asked what they want to send.

All links go to version **0.14.0** from August 2026. Newer ones will look different.

## Following a segment

1. [`Interface::poll`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/iface/interface/mod.rs#L480) is the round of our driver: take what has arrived, then send what there is.
2. [`process_ethernet`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/iface/interface/ethernet.rs#L4) is our `frame_in`.
3. [`Socket::process`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/tcp.rs#L1585) is our `next_arrived`, in one function with more than 600 lines. Read it with the RFC next to it. You'll recognise every question: does it fit into the window? Is the reset real? Is the confirmation new?
4. What's out of order goes into the [`Assembler`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/storage/assembler.rs#L97). It only remembers *where* the gaps are. The bytes lie in the receive buffer already, at the right place. So it needs no memory for each piece.
5. [`Socket::dispatch`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/tcp.rs#L2433) is our `next_segment`, and [`poll_at`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/tcp.rs#L2860) our `next_time`.

> [!IMPORTANT]
> **Pause and predict**
>
> Look at [`SeqNumber`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/wire/tcp.rs#L79). It *has* a `<`, and ours doesn't, on purpose. Is theirs wrong?

No. Their `<` compares by distance, like our `before`. It reads better: `if ack < self.local_seq_no`. The price is that this type breaks a rule that everybody expects from `<`: if a < b and b < c, then a < c. With numbers that run in a circle, that isn't always true. Two good people can decide this differently.

## What's the same, and what isn't

| Ours | smoltcp | What's different |
|---|---|---|
| buffers of 256 KiB that grow | buffers that you hand over | on a small device, you decide about every byte |
| at most 32 gaps | [a number that's fixed when you compile](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/storage/assembler.rs#L97) | by default only a few |
| `Timing` | [`RttEstimator`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/tcp.rs#L163) | the same RFC |
| three fields for clocks | [`enum Timer`](https://github.com/smoltcp-rs/smoltcp/blob/v0.14.0/src/socket/tcp.rs#L283) | only one can run at a time, and the compiler knows it |
| NewReno | none, Reno or CUBIC | you choose, also when you compile |
| tasks and wakers | you call `poll` yourself | [Embassy](https://embassy.dev) puts `async` on top |
| TCP, `ping` | also UDP, IPv6, DHCP, DNS, and radio | |

And in **Linux**? The same things are in [`tcp_input.c`](https://github.com/torvalds/linux/blob/v7.3/net/ipv4/tcp_input.c), 7,812 lines, from more than thirty years. Don't read it from the top. Look for one thing that you know: [`tcp_rtt_estimator`](https://github.com/torvalds/linux/blob/v7.3/net/ipv4/tcp_input.c#L1070) is our `measured`, [`tcp_data_queue_ofo`](https://github.com/torvalds/linux/blob/v7.3/net/ipv4/tcp_input.c#L5387) our `keep` ("ofo" is "out of order"), and [`tcp_validate_incoming`](https://github.com/torvalds/linux/blob/v7.3/net/ipv4/tcp_input.c#L6328) decides about resets. You'll be surprised how much of it you understand.

## The bug that we had in common

In [chapter 3](hello.md), I told you about seed 40: at the end of `TimeWait`, my connection threw away what the program hadn't read yet. When I was looking for material for this page, I found [issue 1279](https://github.com/smoltcp-rs/smoltcp/issues/1279) in smoltcp, from 17 December 2026:

> "tcp: received data that is still unread when the TIME-WAIT timer expires is discarded"

It's the same mistake, in a project that's ten years old and used in real products. It's reported beautifully, too: what's wrong, what one would expect, what the standard says and what it leaves open, how to reproduce it, and a test. When you write your first report, take it as a model.

And it worked in the other direction as well. smoltcp had fixed three things in its TCP in October: a loss while there's no space ([1219](https://github.com/smoltcp-rs/smoltcp/pull/1219)), a goodbye into a full window ([1223](https://github.com/smoltcp-rs/smoltcp/pull/1223)), and a repetition that was forgotten if the card was busy ([1216](https://github.com/smoltcp-rs/smoltcp/pull/1216)). I checked each of them in ours. The first two became tests in `loss.rs`, and they passed. That's a habit worth having: **the bugs of others are free test cases.**

## Build it and run its tests

```bash
git clone --branch v0.14.0 https://github.com/smoltcp-rs/smoltcp ~/cloud-build/smoltcp
cd ~/cloud-build/smoltcp
cargo test --lib
```

673 tests, in less than a second. A state machine without a clock is a pleasure to test.

> [!TIP]
> **Try it**
>
> Break it! In `src/socket/tcp.rs`, look for `local_rx_dup_acks == 3`, and make it 2. Which tests notice? Then let `SeqNumber` compare directly, in `src/wire/tcp.rs`: `self.0.partial_cmp(&other.0)`. Of 673 tests, how many notice that?

## Your first contribution

> [!WARNING]
> **No code from an AI. None.**
>
> smoltcp follows the [LLM policy of NLnet Labs](https://nlnetlabs.nl/llm-policy/). All code and documentation must be written by a person. You may use a tool to search or to check your own work, but you have to say so in reports, and you must understand and verify everything yourself. Whatever breaks these rules may be closed without a word.
>
> So this book can bring you to the door, and you have to go through it alone. After this part, you can.

These are recent ones from people outside:

| Change | Lines |
|---|---|
| [Limit a window at the edge that was promised](https://github.com/smoltcp-rs/smoltcp/pull/1223) | 3 |
| [Switch off a clock that nobody needs any more](https://github.com/smoltcp-rs/smoltcp/pull/1242) | 27 |
| [Begin at the front of an empty buffer](https://github.com/smoltcp-rs/smoltcp/pull/1255) | 21 |

How to begin:

1. **Read the open issues of the last weeks.** In the second half of December 2026, about a dozen came in, and many describe a single wrong line, such as [an `&` that should be an `|`](https://github.com/smoltcp-rs/smoltcp/issues/1285). Look whether somebody has begun already, and say that you'd like to do it.
2. **Reproduce it first.** Write the test that fails. Often, that's the larger half of the work, and it's worth something even if you don't find the solution.
3. **Look for a wrong test.** [Issue 1291](https://github.com/smoltcp-rs/smoltcp/issues/1291) is about a test that doesn't check what it says. After this book, you have an eye for that.
4. **Use the fuzzer.** The folder `fuzz` has programs that throw random bytes at the parsers. Let one run overnight.

## Questions that you may hear in an interview

Say your answer out loud before you open it.

<details>
<summary><b>1. What happens when you type a URL and press Enter?</b></summary>

The browser looks up the name (DNS) and gets an IP address. It opens a TCP connection to port 443: three packets. Then both sides agree on an encryption (TLS), and the browser sends its HTTP request. Below that, each segment goes into an IP packet, and that into a frame to the router, whose card address comes from ARP. The answer comes back in many segments, which TCP puts in order. Offer to go deeper where you know most.

</details>

<details>
<summary><b>2. Why three packets, and not two?</b></summary>

Both sides choose a first number, and each must know that the other one has it. With two packets, the server never learns whether its number has arrived. An old hello from the past could open a connection that nobody wants.

</details>

<details>
<summary><b>3. How does TCP notice that a segment is lost?</b></summary>

In two ways. If later segments arrive, the receiver confirms the same number again and again, and after three of those the sender sends the missing one. Otherwise by the clock: no confirmation within a time that's calculated from the measured round trips, and doubled after each failure.

</details>

<details>
<summary><b>4. What's the difference between flow control and congestion control?</b></summary>

Flow control protects the receiver: it says how much space it has. Congestion control protects the network, which can't say anything. The sender estimates it from losses or delays. What's sent is the smaller of the two.

</details>

<details>
<summary><b>5. What's TIME-WAIT, and why do you see it on servers?</b></summary>

Whoever closes first keeps the connection for a while, in case its last confirmation got lost, and until old packets have died out. If a server closes first, it collects thousands of them. Better let the client close, or reuse connections.

</details>

<details>
<summary><b>6. A small request takes exactly 40 ms longer than it should. What do you suspect?</b></summary>

Nagle's algorithm together with delayed acknowledgements. The sender holds back a small piece until the last one is confirmed, and the receiver waits with that. I'd look for two writes before a read, set `TCP_NODELAY`, or write everything at once.

</details>

<details>
<summary><b>7. The line has 1 Gbit/s, but a download over the ocean only reaches 20 Mbit/s. Why?</b></summary>

At most one window is under way for each round trip. With 256 KiB and 100 ms, that's 21 Mbit/s, whatever the line can do. The window must be at least speed times round trip, here 12.5 MB. After that I'd look at losses.

</details>

<details>
<summary><b>8. "Connection reset by peer" and "connection timed out": what's the difference?</b></summary>

With a reset, somebody is there and has said no: the program has crashed, nobody listens on the port, or something in between broke it off. With a timeout, nothing came back at all: a cable, a firewall that drops packets silently, or a wrong address.

</details>

<details>
<summary><b>9. How would you test a network protocol?</b></summary>

I'd keep it free of I/O and clocks, so that segments and the time are just values. Then a simulated network with a seed can lose, double and reorder, millions of times, and each failure can be repeated. In addition, against a real other implementation, because my own two sides could share a misunderstanding.

</details>

<details>
<summary><b>10. Why is QUIC built on UDP, and not a better TCP?</b></summary>

TCP is in the kernels, and in the boxes in between that inspect it. A change takes a decade to arrive. QUIC runs in the program, encrypts nearly everything so that nobody in between can depend on it, and has several streams, so that one lost packet doesn't stop all of them.

</details>

## What you've built

The four questions of a systems engineer:

1. **Who owns this?** Nobody owns a connection. Two programs remember the same thing, and all the effort is about keeping it the same.
2. **What does it cost?** A round trip. Whoever saves one wins more than with any clever code.
3. **What if it stops right here?** Then somebody else must ask again. Every message can get lost, also the one that says "go on".
4. **How would I know?** Build a world in which everything goes wrong, and play it a million times.

In the next part, we'll store something. And what we write must still be there after somebody has pulled the plug.

# Packets That Lie

> **Source:** `net/src/wire/ipv4.rs`, `net/src/wire/icmp.rs`, `net/src/host.rs` · **You'll learn:** what IP promises (nearly nothing), how a checksum works, and why every length in a packet is a trap.

Inside of the frame is an **IP packet**. Ethernet brings it to the next machine, and IP brings it *anywhere*: each router on the way reads the address and passes it on.

What does IP promise? That it tries. A packet may get lost, arrive twice, or be overtaken by a later one. Nobody tells you. It sounds careless, but it's the reason why the internet works at all. The routers in the middle remember nothing. Everything difficult happens at the two ends, and that's us.

## Twenty bytes

This is the beginning of a real packet, recorded with `tcpdump -x`:

```text
45 00 00 3c  60 68 40 00  40 06 c6 43  0a 07 00 01  0a 07 00 02
```

| Bytes | Meaning |
|---|---|
| `45` | version 4, and a header of 5 × 4 = 20 bytes |
| `00 3c` | 60 bytes in all |
| `60 68`, `40 00` | a number for the pieces if it's cut up, and "please don't cut it up" |
| `40` | 64 routers may pass it on. Each takes one away, so that lost packets don't circle forever |
| `06` | inside is TCP. `01` is ICMP |
| `c6 43` | the checksum |
| `0a 07 00 01`, `0a 07 00 02` | from 10.7.0.1 to 10.7.0.2 |

## Never trust a length

> [!IMPORTANT]
> **Pause and predict**
>
> A packet says that it has 1,000 bytes. The frame has only 60. And another one says 31 bytes, and the frame has 60. Which of these can happen without anybody being evil?

The second. Ethernet frames must have at least 60 bytes, so small packets are filled up with rubbish at the end. If you take everything behind the header for data, you read rubbish. The first one is broken, or an attack. A program that believes it reads 940 bytes that aren't its own. That's how *Heartbleed* worked in 2014: "send me back these 65,535 bytes", with a single byte attached. The server sent back its own memory, with passwords in it.

```rust
{{#include ../../../net/src/wire/ipv4.rs:parse}}
```

Two of our planted mistakes are here: one takes the padding for data, and the other believes the length. One test, `length_lies`, catches both.

## The checksum

A cable can flip a bit. IP's checksum is from a time when every instruction counted, and it's beautifully simple:

```rust
{{#include ../../../net/src/wire/mod.rs:checksum}}
```

Add up all pairs of bytes, and turn the result around. Why turn it around? Because the receiver then adds up *everything*, including the checksum, and the sum must be all ones. So checking is the same function.

> [!IMPORTANT]
> **Pause and predict**
>
> It's only an addition. Which kind of damage doesn't it notice?

If two pairs of bytes swap places, the sum stays the same. If one bit flips from 0 to 1 and the same bit in another pair from 1 to 0, too. It finds each single wrong bit, but not all double ones. Ethernet has a much better one of its own (a CRC), and a program that really must be sure adds another one on top. Git and TLS do that.

That's why our simulated network, which you'll meet in [chapter 5](loss.md), never damages more than one bit of a packet. With two, now and then a wrong one would come through, and nobody could blame our TCP for it.

## Ping

The simplest thing that you can say in an IP packet is "are you there?" That's ICMP. An echo has a kind (8 is the question, 0 the answer), a checksum, two numbers, and some data. The answer is the same packet with another kind. That's all that `ping` is.

And here's the front door, where everything comes in:

```rust
{{#include ../../../net/src/host.rs:frame_in}}
```

Whatever is wrong is counted and forgotten. No answer, no repair, no message for each. If somebody sends a million broken packets, you don't want a million lines in your log.

> [!TIP]
> **Try it**
>
> With `ping_me` running: `ping -c 1 -s 1472 10.7.0.2`, and then with 1473. The first one is exactly 1,500 bytes with its headers, which is the most that fits into a frame. For the second one, Linux cuts the packet into two pieces, and we don't understand pieces. That's a `shortcut:` in the code.

> [!WARNING]
> **Common mistake: testing with your own packets**
>
> If the same person writes `parse` and `write`, both can contain the same mistake, and the test "there and back" is green. So use bytes that somebody else has made. `tests/recorded.txt` is a conversation between two Linux programs, and the checksum test is the example from the standard itself.

> [!NOTE]
> **What could be different**
>
> - **Let the card do it.** Real network cards calculate checksums in hardware. That's why `tcpdump` on your laptop often says "incorrect" for packets that you send yourself: the card hasn't filled it in yet.
> - **A parser from a library.** Good ones exist, such as `etherparse`. But reading headers is how you learn to read a trace, and a trace is what you'll have when something is broken at night.

## Exercises

1. Calculate by hand: is the checksum in the example above right? (Add the ten pairs. If it gets longer than four digits, add the front to the back.)
2. `traceroute` finds out which routers are on the way. It only uses one field of the header for that. Which one, and how?
3. Why does our `Host` not answer if the *sender's* address is outside of our network, although the packet is good?

<details>
<summary><b>Solutions</b></summary>

1. 4500 + 003c + 6068 + 4000 + 4006 + c643 + 0a07 + 0001 + 0a07 + 0002 = 1fffe, and 1 + fffe = ffff. All ones, so it's right.
2. The number of routers that may pass it on (TTL). It sends packets with 1, 2, 3 and so on. The router that takes away the last one throws the packet away, and tells the sender with an ICMP message. So each of them says who it is.
3. We couldn't reach it. The answer would have to go to a router, and we have none. It's a `shortcut:`. Answering to such an address with ARP would be useless: nobody in our network has it.

</details>

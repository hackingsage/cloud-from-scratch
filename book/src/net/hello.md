# Three Packets to Say Hello

> **Source:** `net/src/seq.rs`, `net/src/wire/tcp.rs`, `net/src/connection.rs` · **You'll learn:** what a connection really is, why it takes three packets to begin one, why it takes a minute to end one, and why its first number is a secret.

IP brings packets, perhaps. TCP makes a **connection** out of them: a stream of bytes in each direction, complete and in order. But nothing in the network knows about connections. No router keeps one, and there's no line between the two machines. A connection exists only because *two programs remember the same thing*.

So what do they have to agree on, before the first byte?

## Every byte has a number

That's the idea on which everything else rests. Each side numbers its bytes. A segment says "here are 1,460 bytes, and the first one has number 5,000". The other side answers "I have everything before 6,460". From these two sentences, you can build everything: find gaps, sort, throw away what came twice, send again.

The numbers have 32 bits, so after 4,294,967,295 comes 0. That happens after 4 GiB, on a fast line after half a minute.

> [!IMPORTANT]
> **Pause and predict**
>
> Is number 5 before or after number 4,294,967,290?

After, if we've just run over the end. Before, if not. A plain `<` can't know that, and it's right nearly always. That makes it such a nice trap. We compare by *distance*: subtract, and look whether the result is less than half of all numbers.

```rust
{{#include ../../../net/src/seq.rs:seq}}
```

`Seq` has no `<` on purpose, so the compiler doesn't let you make this mistake. Our tests begin connections just before the end.

## Hello

Now to the three packets. Here's a real one between two Linux programs, recorded with `tcpdump -S`:

```text
10.7.0.1.48138 > 10.7.0.2.80: Flags [S],  seq 1530857093, win 64240, options [mss 1460,...,wscale 10]
10.7.0.2.80 > 10.7.0.1.48138: Flags [S.], seq 748955503, ack 1530857094, win 65160, options [...]
10.7.0.1.48138 > 10.7.0.2.80: Flags [.],  ack 748955504, win 63
```

1. "Hello, my bytes begin behind number 1,530,857,093." (`S` is SYN)
2. "Hello, mine begin behind 748,955,503. And I've heard yours." (`.` is ACK)
3. "And I've heard yours."

Afterwards, both know both numbers, *and both know that the other one knows them*. With two packets, the second one couldn't be sure that its number has arrived.

The hello itself has a number, as if it were a byte. So it can be confirmed, and sent again if it gets lost, with the same machinery as everything else. That's elegant, and the reason for many a `+ 1`.

Along with it, they say what's only said once: the largest piece that they can take (MSS), and how to read their windows. That comes in the [next chapter](stream.md).

## Why a secret number?

> [!IMPORTANT]
> **Pause and predict**
>
> Why do the numbers begin anywhere, and not with 0?

There are two reasons. The first is about the past: you close a connection, and open a new one with the same ports. An old packet, which was stuck somewhere, arrives now. If both had begun with 0, it would fit right in.

The second is about strangers. Anybody can send a packet that claims to be from 10.7.0.1. If the attacker can guess your next number, they can put words into somebody else's mouth, without ever seeing an answer. In 1994, Kevin Mitnick broke into a computer that way. So the number has to go on with the clock (for the past) and depend on a secret (for the strangers):

```rust
{{#include ../../../net/src/host.rs:first_number}}
```

The clock makes 250,000 numbers in a second. A connection with more than 250 KB per second overtakes it easily. So if a new connection takes the place of an old one that we still remember, it also begins behind the last number of that one.

Our simple first TCP begins with 1000 each time. It says so in the code.

## The states

What may come next depends on what has been said already. TCP has eleven states for that, and the names are the same in every system. You've seen them in `ss` or `netstat`:

```rust
{{#include ../../../net/src/connection.rs:state}}
```

```mermaid
stateDiagram-v2
    [*] --> SynSent: we say hello
    [*] --> SynReceived: they say hello
    SynSent --> Established: hello back
    SynSent --> SynReceived: both at once
    SynReceived --> Established: confirmed
    Established --> FinWait1: we say goodbye
    Established --> CloseWait: they say goodbye
    FinWait1 --> FinWait2: confirmed
    FinWait1 --> Closing: they do, too
    FinWait2 --> TimeWait: they say goodbye
    Closing --> TimeWait: confirmed
    CloseWait --> LastAck: we say goodbye
    LastAck --> [*]: confirmed
    TimeWait --> [*]: after a minute
```

On the left is the side that says goodbye first, and on the right the other one.

## Goodbye takes longer

There are two directions, and each is closed by itself: "that was my last byte" (FIN). The other one may go on sending for as long as it likes. `curl` could close its direction after the question, and still read the answer. That's a *half-closed* connection.

And then there's `TimeWait`. Everything is said, everything is confirmed, and still we keep the connection for a minute.

> [!IMPORTANT]
> **Pause and predict**
>
> Our last packet is the confirmation of their goodbye. Why can't we forget everything right after sending it?

It may get lost. Then they send their goodbye again, and somebody must be there to confirm it. If we had forgotten everything, we'd answer "there's no such connection", and they'd report an error for a conversation that went perfectly well. And packets of the old connection may still be on their way. Until they've died out, nobody should use the same two ports.

If you've ever restarted a server and got "address already in use", you've met this state.

> [!TIP]
> **Try it**
>
> ```bash
> ./net-shell
> cargo run --release --example hyper_on_net &
> curl http://10.7.0.2/
> ss -tan
> ```
>
> `ss` shows Linux's side in `TIME-WAIT`, because `curl` hung up first.

## Broken off

A reset (RST) says: "there's no such connection". You get one if nobody listens on a port, or if the program on the other side has crashed. It ends everything at once.

That makes it interesting for people who want to disturb. If any reset ended a connection, a stranger would only have to hit the *window*, tens of thousands of numbers wide, to cut you off. So we only believe it if the number is exactly right. If it's somewhere in the window, we answer with a normal confirmation. If the reset was real, the other side says it again, this time with the right number. (RFC 5961, from 2010. TCP is from 1981.)

> [!WARNING]
> **Common mistake: cleaning up too well**
>
> At the end of `TimeWait`, my connection threw away everything. That's what "closed" means, isn't it? But the program hadn't *read* everything yet. Whoever was slower than a minute lost the end of the data, without any error. Our random tests found it in seed 40. The connection is one thing, and what has arrived is another. It belongs to the program.

> [!NOTE]
> **What could be different**
>
> - **QUIC**, which carries HTTP/3, says hello and agrees on the encryption in the same packets, and can send the first question along with them. TCP with TLS needs two trips before the first byte.
> - **No state for half a hello.** Somebody can send millions of hellos and never the third packet. We keep 128 at most, and ignore the others. Linux can put everything that it needs to remember into its *first number* instead, and keep nothing (SYN cookies).

## Exercises

1. Why does our `Connection::accept` not send anything itself?
2. Both sides say hello at the same moment. Follow the diagram: which packets are sent, and through which states do they go?
3. Look for `may_be_replaced`. When may a new hello take the place of a connection in `TimeWait`, although the minute isn't over?

<details>
<summary><b>Solutions</b></summary>

1. A connection has no card and no clock. It only says what it wants to send when somebody asks (`next_segment`). That's why the tests can play a whole network in memory, and send an hour into the past in a millisecond.
2. Both send SYN and are in `SynSent`. Each gets a SYN without a confirmation, goes to `SynReceived`, and sends its hello again, now with a confirmation. When that arrives, both are `Established`. It takes four packets, and nobody has listened anywhere.
3. If its number is behind everything that we've seen. Then no old packet can fit into the new connection. Without this rule, a client that uses the same port again would have to wait for a minute.

</details>

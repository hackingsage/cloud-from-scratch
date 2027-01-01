# Not Too Much

> **Source:** `net/src/congestion.rs`, `net/src/connection.rs` · **You'll learn:** how millions of computers share the internet without ever talking to each other about it, how a connection finds its speed, and how two good ideas together make a program slow.

The window says how much the *receiver* can take. But what about everything in between? Some router on the way has a slow line, and a queue in front of it. If more arrives than leaves, the queue grows. When it's full, packets are thrown away.

No router tells you its speed. You have to find it out, and the only sign that you get is a loss.

## Feel your way

Each sender keeps a second limit of its own, the **congestion window**. It's not in any packet. It's only our own estimate of what the network can take. We send as much as the *smaller* of the two windows allows.

```rust
{{#include ../../../net/src/congestion.rs:confirmed}}
```

- **Begin** with ten segments. For each confirmed byte, one more byte is allowed. So the window *doubles* with each round trip. That's called *slow start*, although it's anything but slow. It's only slow compared with sending everything at once, which is what they did until the collapse.
- **A loss** means: too much. Go down to half, and from now on grow by only one segment for each round trip.
- **Nothing comes back at all**: begin again with one segment.

This is NewReno. Here's how it looks on a line with one megabyte per second, 40 milliseconds there and back, and a queue that holds 50 milliseconds. Each row is 0.2 seconds, and some at the beginning are left out:

```text
 0.0 s   14600 ####
 0.2 s  109500 ####################################
 0.4 s  171550 #########################################################
 1.0 s  151110 ##################################################
 1.6 s  127750 ##########################################
 2.2 s  107310 ###################################
 2.8 s   86870 ############################
 3.0 s   93440 ###############################
 3.2 s  112420 #####################################
 3.4 s  134320 ############################################
 3.6 s  154760 ###################################################
 3.8 s  176660 ##########################################################
 4.0 s   43800 ##############
 4.2 s   48180 ################
 4.4 s   54020 ##################
 4.6 s   58400 ###################
 4.8 s   62780 ####################
 5.0 s   67160 ######################
 5.2 s   71540 #######################
 5.4 s   75920 #########################
 5.6 s   78840 ##########################
 5.8 s   83220 ###########################
 6.0 s   86140 ############################
 6.2 s   89060 #############################
 6.4 s   45260 ###############
 6.6 s   51100 #################
 6.8 s   56940 ##################
```

At the top, slow start runs far beyond what fits. Many segments are lost at once, and it takes over three seconds to fill all the gaps, one for each round trip. (With exact information about what's missing, that would go much faster.) From second 4 on, you see the famous **sawtooth**: up in small steps, a loss, down to half, and up again. In every such line that you'll ever see, the teeth have this shape.

> [!IMPORTANT]
> **Pause and predict**
>
> Two connections share a line. One has a window of 100 segments, and the other one of 20. Both follow these rules. What happens after a while?

They get closer to each other. Both grow by the same amount, one segment for each round trip. But with a loss, the large one gives up 50, and the small one only 10. After some rounds, they're nearly equal. **That's how the internet is shared**: nobody decides it, and nobody even knows about the others. It only works because nearly everybody plays by the rules.

## Which bytes now?

```rust
{{#include ../../../net/src/connection.rs:choose}}
```

The last part deals with small segments. A program that writes single letters would send 54 bytes of headers for each. So small ones wait as long as others are under way, because more may come soon. That's **Nagle's algorithm**, from 1984.

## Two good ideas

There's a second way to save packets. If the receiver gets data, it doesn't confirm at once. Perhaps the program will answer in a moment, and then the confirmation can travel along for free. So it waits, with us for 40 milliseconds. That's called **delayed acknowledgement**.

> [!IMPORTANT]
> **Pause and predict**
>
> A client writes a question in two small pieces, `write(head)` and `write(body)`, and then waits for the answer. Both ideas are at work. What happens?

1. The head goes out at once, because nothing else is under way.
2. The body is small, and something is under way. So Nagle says: wait until the head is confirmed.
3. The server gets the head, and can't answer half a question. So its confirmation waits for company.

Both wait for each other, politely, until the 40 milliseconds are over. For *each* question. A network where the round trip takes 10 milliseconds suddenly needs 60. Our test `two_good_ideas` measures exactly that: 60 milliseconds, and 10 without Nagle.

It's one of the most famous performance problems of all, and you'll meet it. The way out is called `TCP_NODELAY`, and in our library `set_nodelay(true)`. Every serious server sets it. Or write the question in one piece.

> [!WARNING]
> **Common mistake: "it's fast on my machine"**
>
> When I first tried the test above, it showed no delay at all. Our receiver confirmed the first bytes immediately, because it wanted to announce its large window anyway. It only happened from the second question on. With such effects, always measure in the middle of a conversation, and not at its beginning.

> [!NOTE]
> **What could be different**
>
> - **CUBIC**, which Linux, Windows and macOS use today. It remembers at which window the last loss happened, goes there quickly, and becomes careful near it. On long and fast lines, NewReno would need minutes to grow back by single segments.
> - **BBR**, from Google. It doesn't wait for losses. It measures the speed of the line and the shortest round trip, and tries to keep the queue empty. YouTube uses it. How fair it is to the others is still being discussed.
> - **ECN**: routers *do* say something. They mark packets when their queue gets long, instead of throwing them away.

## Exercises

1. Draw your own curve: `cargo test --release --test curve -- --ignored --nocapture`. Then make the queue in `tests/curve.rs` four times as long. What gets better, and what gets worse?
2. Why does a connection begin again with ten segments after a long pause, although it had found its speed?
3. `curl` downloads 14 KB and then 15 KB, over a line with a round trip of 100 ms. Why can the second one take 100 ms longer?

<details>
<summary><b>Solutions</b></summary>

1. There are fewer losses, and the line is never idle. But now 200 milliseconds of data wait in the queue, and *every* packet that goes through waits with them, also those of your video call. That's called *bufferbloat*.
2. In the meantime, others may have taken the space. If it sent its old window at once, that would be a burst into a network that it doesn't know any more.
3. Ten segments are 14,600 bytes. What doesn't fit into them has to wait for the first confirmations: one more round trip. That's why people try to keep the most important part of a web page below 14 KB.

</details>

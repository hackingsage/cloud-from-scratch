# What's on the Wire

> **Source:** `net/net-shell`, `net/src/card.rs`, `net/src/wire/ethernet.rs`, `net/src/wire/arp.rs` · **You'll learn:** how to build a network without a cable and without root, what a frame looks like byte by byte, and how one machine finds another.

You type `curl http://10.7.0.2/`, and a page appears. Between these two moments, dozens of packets fly back and forth. Some of them may get lost, and you never notice. In this part we write the other end of that conversation, all of it: from the bytes on the network card up to a connection. At the end, `curl` talks to our own TCP and doesn't see a difference.

Normally, the kernel does all of this. So first we need a place where we can do it instead.

## A network of our own

Linux can make a network card that doesn't exist. It's called a **TAP** device. On one side, it looks to Linux like an ordinary card with a cable. On the other side isn't a cable, but a file. If Linux sends a frame, our program can `read` it, and if we `write` one, it arrives at Linux as if it had come over the cable.

> [!IMPORTANT]
> **Pause and predict**
>
> Whoever may create network cards and give them addresses can redirect the traffic of the whole machine. So you need to be root for that. How can we do without?

We make a world in which we *are* root. `unshare -Urn` starts a program in a new **namespace**: it has its own list of users and its own network, completely empty. In there we may do everything, because nothing of it exists outside. Containers work like that, and Part VI is about it. The script `net-shell` does this:

```bash
{{#include ../../../net/net-shell}}
```

```bash
cd net
./net-shell          # Linux is 10.7.0.1 in here, and 10.7.0.2 is free for us
ip addr
```

Our program takes over the other end of the card:

```rust
{{#include ../../../net/src/card.rs:open}}
```

It's one of the few places in this part with `unsafe`: an `ioctl`, one of those old system calls that can mean anything.

## A frame

In there, somebody wants to talk to 10.7.0.2. This is the first thing that comes out on our side, recorded with `tcpdump -XX`:

```text
ffff ffff ffff a66a 5d9a e483 0806 0001  .......j].......
0800 0604 0001 a66a 5d9a e483 0a07 0001  .......j].......
0000 0000 0000 0a07 0002                 ..........
```

What's this? It's an **Ethernet frame**, and the beginning is always the same:

| Bytes | | |
|---|---|---|
| `ff ff ff ff ff ff` | to | everybody |
| `a6 6a 5d 9a e4 83` | from | the card that sends it |
| `08 06` | what's inside | ARP. `08 00` would be IP |
| the rest | | |

These six-byte addresses are called **MAC addresses**. Each network card has one from its manufacturer, and Linux makes one up for virtual cards. They're only good for one network. Your laptop's MAC address never gets further than your router.

```rust
{{#include ../../../net/src/wire/ethernet.rs:frame}}
```

Reading bytes from strangers is the most dangerous thing that a network program does. So nothing in this part takes a byte with `bytes[17]`. Everything goes through a reader that gives `None` if there isn't enough:

```rust
{{#include ../../../net/src/wire/mod.rs:reader}}
```

With `?` behind each step, a packet that's cut off simply isn't understood, wherever it was cut. A test tries that for every kind of packet, and every length.

## Who has this address?

Linux wants to send something to 10.7.0.2. That's an IP address. But the card can only send to MAC addresses. Who has 10.7.0.2?

It asks everybody. That's **ARP**, and that's the frame above. The rest of it says: *"I'm a6:6a:5d:9a:e4:83 and have 10.7.0.1. Who has 10.7.0.2?"* Whoever has it answers, to the one who asked: "I do, and this is my MAC address". Both remember the answer for a while.

> [!IMPORTANT]
> **Pause and predict**
>
> What stops another machine in the network from answering "I have 10.7.0.2"?

Nothing. ARP is from 1982, and everybody in a network trusted everybody. It's called *ARP spoofing*, and it's the reason why you shouldn't trust a network just because you're in it. Encryption helps, because the wrong machine can't read what it gets.

We can at least not make it too easy. Our `Host` only believes an *answer* if it has asked. But whoever *asks* also says who they are, we believe that as well, and it can be just as false. That's how ARP is meant. It remembers 256 neighbours at most, so that nobody can fill its memory, and it forgets them after a minute.

## Try it with ping

```bash
./net-shell
cargo run --release --example ping_me &
tcpdump -Z root -i cloud0 -n &
ping -c 1 10.7.0.2
```

```text
ARP, Request who-has 10.7.0.2 tell 10.7.0.1, length 28
ARP, Reply 10.7.0.2 is-at 02:00:00:00:00:02, length 28
IP 10.7.0.1 > 10.7.0.2: ICMP echo request, id 64782, seq 1, length 64
IP 10.7.0.2 > 10.7.0.1: ICMP echo reply, id 64782, seq 1, length 64
```

The first two lines are what you've just read about. How the other two work comes in the next chapter.

> [!WARNING]
> **Common mistake: one packet waits**
>
> If we want to send something and don't know the MAC address yet, we ask, and the packet has to wait. My first version kept *one* packet for each neighbour. That's what many small systems do, and nobody notices with `ping`. Then a test opened a hundred connections at once. One hello waited, and 99 were thrown away. They were sent again after a second, so everything worked. It was only strangely slow at the beginning.

> [!NOTE]
> **What could be different**
>
> - **TUN instead of TAP.** Then the card carries IP packets without frames, and there's no ARP. VPNs such as WireGuard do that.
> - **Real cards.** With `AF_PACKET` or DPDK, a program can take frames directly from the hardware, past the kernel. That's how very fast firewalls and load balancers work.
> - **IPv6** doesn't have ARP. It asks with a normal packet that only a few machines have to listen to. In `tcpdump` without a filter, you'll see Linux trying that on our card, too. We ignore it.

## Exercises

1. In `net-shell`, run `ip neigh` before and after a `ping`. What does it know?
2. Start `ping_me`, and then a second one. What does it say, and why is that good?
3. Our own MAC address begins with `02`. Why not simply with random bytes?

<details>
<summary><b>Solutions</b></summary>

1. Before: nothing. Afterwards: `10.7.0.2 dev cloud0 lladdr 02:00:00:00:00:02 REACHABLE`. A while later it says `STALE`: known, but old enough to ask again.
2. "another program uses `cloud0`". If two programs shared the card, each would get some of the frames. Both would answer with half of what they need to know.
3. In the first byte, two bits have a meaning. The lowest says "this is for a group". A card with such an address would be ignored. The second lowest says "made up locally", and we should set it, so that we never clash with a manufacturer. `02` is exactly that.

</details>

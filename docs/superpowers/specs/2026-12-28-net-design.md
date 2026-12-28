# Project 4, the TCP/IP stack: design

Status: waiting for Arul's approval.

Part of [A Cloud From Scratch](2026-12-26-cloud-from-scratch-design.md). Its rules for the repo, the book, dependencies and measurements apply here too.

## What and why

`net` is a Rust library that speaks TCP/IP without the kernel's help. It gets raw Ethernet frames from a virtual network card, and makes connections out of them. Packets get lost, arrive twice or in the wrong order, and TCP turns
that into a reliable stream. Everybody uses it, and few can say what happens when a packet is missing. It's also a classic in interviews: "what happens when you type a URL?"

**Decided by Arul:** a TCP/IP stack, in Rust, as project 4. The rest is Claude's proposal.

### Goals

- Linux can't tell the difference: `ping` gets answers, and `curl` downloads from a server on our stack, and our client downloads from a server on Linux's.
- It stays correct on a bad network: with lost, doubled, damaged and reordered packets, every byte arrives once and in order.
- It runs on the runtime from project 3, with the same functions for sockets. So the `hyper` server from there runs on it too.

### Non-goals

- IPv6, TLS, UDP for users, DNS, DHCP, being a router, and packets in fragments.
- Selective acknowledgements (SACK), timestamps and a second congestion algorithm. The book says what they'd bring.
- Replacing Linux's stack. No protection against floods beyond fixed limits.
- Being reachable from the internet. It talks to Linux on the same machine.

### What would make it a failure

- One wrong, missing or doubled byte.
- A connection that hangs although the network works again.
- A strange packet that makes it panic, or lets its memory grow without limit.
- It floods a slow network, because it sends again too soon.

## Approaches

| | Trade-off | |
|---|---|---|
| A. From Ethernet up, all by hand | A virtual card that carries frames (TAP). Includes ARP, "who has this address?", for about 100 lines more. Project 8's virtual machine needs the same card | **Claude's recommendation** |
| B. From IP up, all by hand | A virtual card that carries IP packets (TUN). A little shorter, but the bottom layer stays a mystery | |
| C. A library for the packet formats, only TCP by hand | Fewer lines about bytes. But building and checking headers is where one learns to read a network trace | |

## What it looks like

```text
$ net-shell                              # a private network: Linux is 10.7.0.1, we are 10.7.0.2
$ cargo run --release --example hyper_on_net &
$ ping -c 1 10.7.0.2
64 bytes from 10.7.0.2: icmp_seq=1 ttl=64 time=0.09 ms
$ curl http://10.7.0.2/
Hello from a TCP made by hand.
```

(The time is an example.) In a program:

```rust
let stack = net::Stack::open("cloud0", "10.7.0.2/24".parse()?)?;
let listener = stack.listen(80)?;
loop {
    let (stream, from) = listener.accept().await?;
    spawn(serve(stream));
}
```

`net::TcpStream` has the same functions as the one in `runtime/`: `read`, `write`, `write_all`, `shutdown`, `poll_read`, `poll_write`.

## How it works

```mermaid
flowchart LR
    L["Linux: curl, ping"] <--> C["virtual network card"]
    C <--> E["Ethernet, ARP"] <--> I["IPv4, ICMP"] <--> T["TCP: one state machine per connection"]
    T <--> S["read and write of your task"]
```

- **The heart does no I/O and has no clock.** A connection is a value with three functions: "this segment has arrived, at this time", "what do you want to send now?", and "when must I ask you again?". So a test can play a whole bad network in memory, with its own time: an hour of waiting takes a millisecond, and
  each seed gives the same run again.
- **One task owns the card and all connections.** `read` and `write` only touch the buffers, and wake that task.
- **Setting up and ending:** all eleven states, also both sides at once, half-closed connections, and `TIME-WAIT`. The first sequence number can't be guessed.
- **Reliable:** what isn't confirmed is sent again. How long to wait is measured for each connection (RFC 6298), and doubled each time. Three equal confirmations mean "one is missing", without waiting. Segments out of order are kept until the gap is closed.
- **Flow control:** we never send more than the other side has space for. If it has none, we ask now and then, because its "now I have space" may be lost. That's a lost wakeup again.
- **Congestion control:** NewReno (RFC 5681 and 6582). It starts slowly, grows, and halves after a loss. The book shows its curve, and explains what CUBIC and BBR do differently.
- **Small packets:** confirmations wait a little for company, and so do tiny writes (Nagle). The book shows how these two good ideas together make a program slow.
- **Limits:** fixed buffers for each connection, and a fixed number of half-open and of all connections. Each length in a packet is checked before it's used.

Dependencies: `libc` for opening the card, and `runtime`. `hyper` only for the example and tests.

The book gets there in steps, as before. First comes a TCP that sends one segment and waits for its confirmation. It's correct, it stays in the repo, and measuring it shows why nobody does it that way.

## A network without administrator rights

A normal user may create a private network world (`unshare -Urn`), be the administrator *in there*, and add a virtual card. Nothing in it touches the VM's real network, and it's gone when the last program in it ends. `net-shell` does that. Linux's own TCP,
`curl`, `ping` and `tc`, which can lose packets on purpose, run inside of it.

**Not checked, because the VM was switched off.** Containers without administrator rights use the same mechanism, and they already ran there. It's the first step of the plan. If it doesn't work, plan B is one command for Arul after each start of the VM:

```bash
sudo ip tuntap add dev cloud0 mode tap user $USER && sudo ip addr add 10.7.0.1/24 dev cloud0 && sudo ip link set cloud0 up
```

## Tests

- **A bad network in memory:** two of our connections talk over a simulated network that loses, doubles, delays, reorders and damages. Thousands of seeds, and at the end each byte must be right, and both sides closed.
- **Against Linux:** `curl` in both directions with checksums, 100 connections at once, `ping`, a client that hangs up in the middle, one that never reads. And the same with `tc netem`: 1%, 5% and 20% loss, reordering, and 50 ms delay.
- **Each rule by itself:** segment by segment from the RFCs, with the expected answer. Also sequence numbers that run over, a window that's zero, and a forged reset.
- **Strange packets:** random and cut off bytes, and real packets with random damage. No panic, and no growing memory.
- **`tcpdump` reads along:** it must find no wrong checksum and no malformed packet.
- **Planted mistakes**, each caught by the test that's meant for it: for example a comparison of sequence numbers that forgets the overflow, a forgotten question at a zero window, or no doubling of the waiting time.

**Measured**, next to Linux's own TCP and to `smoltcp`, over the same virtual card: speed with 0%, 1% and 5% loss, the time for a small question, and the start of a connection. Linux will win clearly, and the book says by how much and why.

## Chapters

1. What's on the Wire: frames, addresses, ARP, and answering `ping`
2. Packets That Lie: IPv4, lengths and checksums, and never trusting any of them
3. Three Packets to Say Hello: the handshake, the states, and saying goodbye
4. A Stream Out of Pieces: sequence numbers, gaps, and one segment at a time
5. When Nothing Comes Back: timeouts, sending again, and testing a bad network in memory
6. Not Too Much: windows, congestion, and two good ideas that hurt each other
7. A Real Server: the runtime, `hyper`, `curl`, and next to Linux
8. The Real One: smoltcp, a first contribution, and interview questions

**The Real One is smoltcp**, as planned. It's a TCP/IP stack in Rust for small devices, and its connections are state machines without I/O, like ours. From June to December 2026, it merged 41 changes by 24 people, and several were about TCP itself. Its label
`good first issue` has only two old entries, but ten new issues came in after 20 December, and many of them describe small, clear bugs. The chapter also shows where to look in Linux's `net/ipv4/tcp_input.c`.

## Done when

- Everything above works, and all tests pass in the VM and in an Ubuntu 24.04 container or on GitHub's machines, where the network may need `sudo`.
- The eight chapters are written, their commands and exercises were tried, and the links check out.
- The numbers come from this laptop, next to Linux's and smoltcp's.
- An independent review is done, and its important findings are fixed.

## Needed from Arul

Approval of this design, a running Fedora VM, and a yes before it's pushed. Perhaps `tcpdump`, if it isn't installed (`sudo dnf install tcpdump`), and plan B's command, if plan A fails.

## Left to the builder

File layout, buffer sizes, the limits, the exact names of functions, and the test programs.

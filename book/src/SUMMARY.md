# Summary

[Welcome](README.md)

# Getting Started

- [How to Read This Book](start/how-to-read.md)
- [Setting Up Your Machine](start/setup.md)
- [Just Enough C](start/just-enough-c.md)
- [The Big Picture: Eight Projects, One Small Cloud](start/big-picture.md)

# Part I: The Memory Allocator (C)

- [Where Memory Comes From](alloc/pages.md)
- [One Free List](alloc/one-list.md)
- [Watching It Go Wrong](alloc/going-wrong.md)
- [Pages, Segments and Size Classes](alloc/segments.md)
- [A Heap for Every Thread](alloc/threads.md)
- [Living Inside Real Programs](alloc/real-programs.md)
- [Proving It](alloc/proof.md)
- [The Real One: mimalloc](alloc/the-real-one.md)

# Part II: The Debugger (Rust)

- [Taking Control](debug/control.md)
- [One Byte](debug/one-byte.md)
- [From Addresses to Lines](debug/lines.md)
- [Step, Next, Finish](debug/stepping.md)
- [Who Called Me?](debug/callers.md)
- [What's in a Variable](debug/variables.md)
- [Threads, Watchpoints and a Memory Bug](debug/hunt.md)
- [The Real One: Delve](debug/the-real-one.md)

# Part III: The Async Runtime (Rust)

- [What Waiting Costs](runtime/waiting.md)
- [A Future by Hand](runtime/future.md)
- [Who Wakes Me?](runtime/wakers.md)
- [Sockets](runtime/sockets.md)
- [Time](runtime/time.md)
- [Many Threads](runtime/threads.md)
- [Real Programs](runtime/real-programs.md)
- [The Real One: Tokio](runtime/the-real-one.md)

# Part IV: The TCP/IP Stack (Rust)

- [What's on the Wire](net/wire.md)
- [Packets That Lie](net/packets.md)
- [Three Packets to Say Hello](net/hello.md)
- [A Stream Out of Pieces](net/stream.md)
- [When Nothing Comes Back](net/loss.md)
- [Not Too Much](net/pace.md)
- [A Real Server](net/server.md)
- [The Real One: smoltcp](net/the-real-one.md)

# Part V: The Storage Engine (Rust)

- [What "Saved" Means](store/saved.md)
- [A Tree of Pages](store/tree.md)
- [Splitting and Merging](store/merging.md)
- [First the Log](store/log.md)
- [Pulling the Plug](store/power.md)
- [Readers Next to a Writer](store/readers.md)
- [A Real Server](store/server.md)
- [The Real One: Turso](store/the-real-one.md)

# Appendix

- [Glossary](appendix/glossary.md)
- [Decision Log](appendix/decisions.md)
- [Reading List](appendix/reading.md)

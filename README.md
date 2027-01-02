# A Cloud From Scratch

*by [Arul Tripathi](https://github.com/hackingsage)*

[![Read the book](https://img.shields.io/badge/read%20the%20book-A%20Cloud%20From%20Scratch-blue?style=for-the-badge)](https://hackingsage.github.io/cloud-from-scratch/)
[![CI](https://github.com/hackingsage/cloud-from-scratch/actions/workflows/ci.yml/badge.svg)](https://github.com/hackingsage/cloud-from-scratch/actions/workflows/ci.yml)

What runs under every server, built for real: from a memory allocator up to a virtual machine, with a book that explains the code.
It's the systems companion of [Inference From Scratch](https://github.com/hackingsage/inference-engine) and
[Ultimate Backend Engineer](https://github.com/hackingsage/ultimate-backend-engineer), and goes below both.

| | Project | Folder | Language | What it teaches | Status |
|---|---|---|---|---|---|
| 1 | Memory allocator | [`alloc/`](alloc/) | C | virtual memory, threads, atomics | **built** |
| 2 | Debugger | [`debug/`](debug/) | Rust | processes, signals, machine code | **built** |
| 3 | Async runtime | [`runtime/`](runtime/) | Rust | `epoll`, wakeups, scheduling | **built** |
| 4 | TCP/IP stack | [`net/`](net/) | Rust | packets, retransmission, congestion | **built** |
| 5 | Storage engine | [`store/`](store/) | Rust | B+trees, crash safety, transactions | **built** |
| 6 | Container runtime | `box/` | Go | namespaces, cgroups, images | planned |
| 7 | eBPF tracer | `trace/` | C + Go | watching the live kernel | planned |
| 8 | Tiny virtual machine | `vm/` | Rust | KVM, virtual devices | planned |

## The book

**[hackingsage.github.io/cloud-from-scratch](https://hackingsage.github.io/cloud-from-scratch/)**

It assumes basic Rust and Go, but no C. To read it locally:

```bash
cargo install mdbook@0.5.4 mdbook-mermaid@0.17.1
mdbook serve book --open
```

## Quick start

You need Linux on an x86-64 processor, with GCC, Make and Python (and Rust for the second project). On Fedora:

```bash
sudo dnf install gcc make git python3
```

```bash
git clone https://github.com/hackingsage/cloud-from-scratch
cd cloud-from-scratch/alloc
make
make test
ALLOC_STATS=1 LD_PRELOAD=~/cloud-build/alloc/liballoc.so python3 -c 'print("hello")'
```

The last command runs Python with our allocator, and prints what it used. The book's chapter
[Setting Up Your Machine](https://hackingsage.github.io/cloud-from-scratch/start/setup.html) explains the rest.

## Project 1: the memory allocator

`liballoc.so` replaces `malloc` in programs that don't know about it.

| | |
|---|---|
| Real programs | runs 823 of Python's own tests, clones and packs a Git repository, and sorts half a million rows in SQLite; loads in Debian 12 too |
| Threads | each has its own heap, without a lock; blocks that another thread frees go home over an atomic list |
| Mistakes | a wrong or repeated `free` stops the program with a clear message, in the cases that the book names |
| Tests | random programs with patterns in every block, ThreadSanitizer, and eleven mistakes that we plant to see whether the tests notice |

Millions of pairs of `malloc` and `free` per second (medians of five rounds, in a Fedora VM with 8 virtual processors on a Core Ultra 9 185H):

| | glibc 2.43 | jemalloc 5.3.0 | mimalloc 3.7.3 | ours |
|---|---|---|---|---|
| Small blocks, 1 thread | 107 | 142 | **194** | 126 |
| Small blocks, 16 threads | 588 | 674 | **806** | 630 |
| Mixed sizes, 16 threads | 56 | 115 | 161 | **176** |
| Large blocks (64 KiB to 1 MB), 16 threads | 0.53 | 2.69 | **2.79** | 0.50 |
| Freed by another thread, 4 threads | 48 | **121** | 82 | 63 |

SQLite is as fast with ours as with the others, within the noise. [How it was measured, and what to be careful about](https://hackingsage.github.io/cloud-from-scratch/alloc/proof.html);
[all numbers](book/data/alloc-bench.txt).

It's made for learning. For real work, take mimalloc or jemalloc.

## Project 2: the debugger

`debug` stops C programs where you say, and shows lines, callers and variables. With `watch`, it finds the line that overwrites a variable.

```text
> watch cart->owner
> continue
thread 1 changed cart->owner: 0x4011b8 "somebody" -> 0xfa <unreadable>
  add_item (cart=0x7f046e810000, price=250) at overflow.c:11
```

```bash
cd debug
cargo build --release
gcc -g -o /tmp/shop tests/programs/shop.c
./target/release/debug /tmp/shop    # then: break add_item, run, print *cart, help
```

| | |
|---|---|
| Checked against GDB | the same stops, callers after each of 150 instructions, and variables, with and without optimisation. Of 969 values in optimised code, it knows 863, and none was wrong |
| A program we didn't write | in mimalloc's stress test, all 54,383 addresses are compared with GDB: 99.6% have the same line, and 96.4% the same functions |
| Threads | 16 threads run over a breakpoint 1,600 times, and it stops 1,600 times |
| Honest | what it can't know, it says: `<optimized out>`. Where it guesses a caller, it says that too |
| Tests | 2,100 damaged files, and seventeen mistakes that we plant to see whether the tests notice |

It needs Rust 1.100, and GDB for the tests. [The story of its worst bug](https://hackingsage.github.io/cloud-from-scratch/debug/hunt.html), and
[all measurements](book/data/debug-bench.txt). For real work, take GDB, LLDB or Delve.

## Project 3: the async runtime

`runtime` lets a few threads look after thousands of connections. It's what Tokio does, made by hand on the standard library and `libc`.

```rust
use runtime::{block_on, net::TcpListener, spawn};

fn main() -> std::io::Result<()> {
    block_on(async {
        let listener = TcpListener::bind("127.0.0.1:8080")?;
        loop {
            let (stream, _) = listener.accept().await?; // a real server waits and tries again, see examples/echo.rs
            spawn(async move {
                let mut buffer = [0; 1024];
                while let Ok(n @ 1..) = stream.read(&mut buffer).await {
                    if stream.write_all(&buffer[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    })
}
```

```bash
cd runtime
cargo run --release --example hyper_server -- /tmp    # then: curl http://127.0.0.1:8080/
```

| | |
|---|---|
| A real server | [`hyper`](https://hyper.rs) runs on it: 1 GiB downloads, 200 at once, and 10,000 open connections that use no processor time while they're quiet |
| Next to Tokio | as fast with an echo server and with `hyper`, from 10 to 10,000 connections. Starting tasks takes up to twice as long |
| Every order of the threads | 11 tests with `loom` for the task, the queue, the channel, and falling asleep |
| Tests | 196 million random tasks in ten minutes, ThreadSanitizer, Miri, and twenty-two planted mistakes, each caught by the test that's meant for it |

It needs Linux on x86-64 and Rust 1.100. [How it was measured](https://hackingsage.github.io/cloud-from-scratch/runtime/real-programs.html), and
[all numbers](book/data/runtime-bench.txt), measured in a Fedora VM on a Core Ultra 9 185H. For real work, take Tokio.

## Project 4: the TCP/IP stack

`net` speaks Ethernet, IP and TCP by itself, behind a virtual network card. `ping` and `curl` talk to it, and Linux doesn't notice.

```bash
cd net
./net-shell                                              # a private network. No root needed, nothing outside is touched
cargo run --release --example hyper_on_net &
ping -c 1 10.7.0.2
curl http://10.7.0.2/
```

| | |
|---|---|
| Against Linux's own TCP | 100 MB with every byte right, 100 downloads at once, and all of it again with lost, doubled, damaged and reordered packets |
| The whole stack | `hyper` on this TCP, on the runtime from project 3 |
| A million bad networks | two random programs on a random network, 18,631 simulated hours in three minutes. 720 connections gave up, 5,308 were broken off by a program, and in all others, every byte arrived once and in order |
| Next to smoltcp | behind the same card, 662 against 456 MiB per second, and with 1% loss 10.2 against 0.68. Opening a connection takes 2.6 times as long |
| Next to Linux | Linux is 3 to 15 times as fast without loss, and with 1% loss up to 40 times. [Why](https://hackingsage.github.io/cloud-from-scratch/net/server.html) |
| Tests | two connections in memory with a clock of their own, 21 tests with Linux on the other side, and 32 planted mistakes, each caught by the test that's meant for it |

It has no IPv6, no SACK and no timestamps. It needs Linux on x86-64, Rust 1.100, and for the tests `curl`, `ping`, `tc` and `tcpdump`.
[All numbers](book/data/net-bench.txt), measured in a Fedora VM on a Core Ultra 9 185H. For real work, take your kernel's TCP, or smoltcp on small devices.

## Project 5: the storage engine

`store` keeps keys and values in a B+tree with a write-ahead log. What it has confirmed is still there after a power cut, and a transaction is there completely or not at all.

```bash
cd store
cargo run --release --bin stored -- ~/cloud-build/shop.db &     # a server for redis-cli, only for this machine
redis-cli -p 7000 SET balance:arul 500
kill -9 %1                                                      # start it again, and ask: it's still there
```

| | |
|---|---|
| A million power cuts | a random program on a simulated disk that loses, tears and reorders whatever isn't saved, also during recovery. No confirmed change was lost, and none was there by half |
| Real files | `kill -9` in the middle of writing, 200 times |
| Readers next to a writer | 4,544 money transfers next to 141,268 complete sums in five seconds, and every sum was right |
| One wait for many | 16 threads, 800 commits, and the disk was asked 111 times |
| Next to SQLite and redb | saving one change is as fast with one thread, and four times as fast with 16, because they share a wait. Loading is a little slower to 1.7 times as slow as redb. Reading with four threads is 3 to 6 times slower, because all pages go through the same locks |
| Next to Valkey | with one change at a time 0.9 times as fast, and with 50 clients half as fast. With 16 commands at once, Valkey is 14 times as fast: it logs the change, and we log the page |
| Tests | a million random operations like Rust's `BTreeMap`, damaged and harmful files, the real `redis-cli`, and 33 planted mistakes, each caught by the test that's meant for it |

One writer at a time, one process per file, no SQL, and the file never gets shorter. The library has no dependencies and no `unsafe`. It needs Linux on x86-64, Rust 1.100, and `redis-cli` for the tests.
[All numbers](book/data/store-bench.txt), measured in a Fedora VM on a Core Ultra 9 185H. For real work, take SQLite.

## License

[MIT](LICENSE)

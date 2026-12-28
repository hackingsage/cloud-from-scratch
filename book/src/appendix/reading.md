# Reading List

Short, on purpose. Each of these is worth your evening.

## Memory allocators

- Daan Leijen, Benjamin Zorn, Leonardo de Moura: *Mimalloc: Free List Sharding in Action* (2019). The paper behind the design that we followed. After this part, you can read it from start to end.
- Emery Berger and others: *Hoard: A Scalable Memory Allocator for Multithreaded Applications* (2000). Explains *blowup*, and why blocks must go home.
- Jeff Bonwick: *The Slab Allocator* (1994). How a kernel does it. Pages with blocks of one size come from here.
- The [malloc page of the glibc wiki](https://sourceware.org/glibc/wiki/MallocInternals): how the allocator works that you use every day.

## Debuggers

- Sy Brand: *Building a Debugger* (2025). A whole book about our Part II, in C++, with much more detail.
- The [DWARF 5 standard](https://dwarfstd.org/dwarf5std.html). Not for reading from start to end. Chapter 2 explains the ideas, and chapter 6.4 the rules for callers.
- `man ptrace`. Long, and every sentence is there because somebody needed it.
- Robert O'Callahan and others: *Engineering Record and Replay for Deployability* (2017). How `rr` can go backwards.

## Async runtimes

- The [Async Book](https://rust-lang.github.io/async-book/) of the Rust project. Short, and official.
- Carl Lerche: [*Making the Tokio scheduler 10x faster*](https://tokio.rs/blog/2019-10-scheduler) (2019). Work stealing, sleeping and waking, from the person who built it. After our chapter 6, you'll recognise every step.
- Alice Ryhl: [*Async: What is blocking?*](https://ryhl.io/blog/async-what-is-blocking/) (2020). The mistake that everybody makes once.
- Dan Kegel: [*The C10K problem*](http://www.kegel.com/c10k.html) (from 1999 on). How it all began, with 10,000 connections.
- `man 7 epoll`, above all the questions and answers at the end.

## Dividing without dividing

- Daniel Lemire, Owen Kaser, Nathan Kurz: *Faster Remainder by Direct Computation* (2019).

## Foundations

- Randal Bryant, David O'Hallaron: *Computer Systems: A Programmer's Perspective*. Virtual memory and linking are the chapters for this part.
- Remzi and Andrea Arpaci-Dusseau: *Operating Systems: Three Easy Pieces*, [free to read](https://pages.cs.wisc.edu/~remzi/OSTEP/). Its chapter on free space covers the first half of this part.
- Mara Bos: *Rust Atomics and Locks*, [free to read](https://marabos.nl/atomics/). The best explanation of acquire and release that I know, also if you write C.
- `man mmap`, `man fork`, `man ld.so`. Really.

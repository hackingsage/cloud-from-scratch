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

## Databases

- Alex Petrov: *Database Internals*. Half of it is about exactly this part: B-trees, logs, recovery.
- [How SQLite is tested](https://www.sqlite.org/testing.html), and [its description of the log](https://www.sqlite.org/wal.html) and [of the file format](https://www.sqlite.org/fileformat2.html). Short, precise, and honest.
- Dan Luu: [Files are hard](https://danluu.com/file-consistency/). How many ways there are to lose data with a simple file.
- Pillai and others: *All File Systems Are Not Created Equal* (2014). They tried all power cuts for eleven known programs.
- PostgreSQL's page about [fsync errors](https://wiki.postgresql.org/wiki/Fsync_Errors), the story of 2018.

## TCP/IP

- [RFC 9293](https://www.rfc-editor.org/rfc/rfc9293): TCP, the standard, rewritten in 2022. Chapter 3.10 says for each state what to do with each segment. That's what we followed.
- W. Richard Stevens, Kevin Fall: *TCP/IP Illustrated, Volume 1*. Every idea, shown with recorded packets.
- Van Jacobson: *Congestion Avoidance and Control* (1988). How the internet was saved from itself, in 25 pages.
- John Nagle's own comments on [the 40 millisecond problem](https://news.ycombinator.com/item?id=10608356), thirty years later.
- `tcpdump -n -S`, on your own machine, while you load a web page. The best book of all.

## Dividing without dividing

- Daniel Lemire, Owen Kaser, Nathan Kurz: *Faster Remainder by Direct Computation* (2019).

## Foundations

- Randal Bryant, David O'Hallaron: *Computer Systems: A Programmer's Perspective*. Virtual memory and linking are the chapters for this part.
- Remzi and Andrea Arpaci-Dusseau: *Operating Systems: Three Easy Pieces*, [free to read](https://pages.cs.wisc.edu/~remzi/OSTEP/). Its chapter on free space covers the first half of this part.
- Mara Bos: *Rust Atomics and Locks*, [free to read](https://marabos.nl/atomics/). The best explanation of acquire and release that I know, also if you write C.
- `man mmap`, `man fork`, `man ld.so`. Really.

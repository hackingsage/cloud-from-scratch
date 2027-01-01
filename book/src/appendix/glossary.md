# Glossary

**Acquire and release.** A pair of memory orders. Whoever reads something with *acquire* also sees everything that the writer did before its *release*. [More](../alloc/threads.md)

**Alignment.** An address is aligned to 16 if it divides by 16. [More](../start/just-enough-c.md)

**ARP.** Finds the network card that has an IP address. [More](../net/wire.md)

**Atomic.** Happens as a whole, so that no other thread can see it half done.

**B-tree.** A flat, wide tree of pages, in which three or four reads find one key among millions. [More](../store/tree.md)

**Backtrace.** The list of all functions that are being called right now. [More](../debug/callers.md)

**Breakpoint.** A place in the program where the debugger wants to stop it. [More](../debug/one-byte.md)

**Budget.** How much a task may do before it's somebody else's turn. [More](../runtime/time.md)

**Cancel safe.** Nothing is lost if this function is dropped while it waits. [More](../runtime/time.md)

**CFA (canonical frame address).** Where the stack was before a function was called. It identifies the call. [More](../debug/callers.md)

**Checkpoint.** Copying what is in the log to its real place, so that the log may begin again. [More](../store/readers.md)

**Class (size class).** All sizes that are rounded up to the same block size. [More](../alloc/segments.md)

**Commit.** The moment from which a transaction has happened. In our store: its mark in the log is on the disk. [More](../store/log.md)

**Compare and exchange (CAS).** Writes a value only if the old one is still what you think it is. [More](../start/just-enough-c.md)

**Congestion window.** How much a sender believes the network can take. [More](../net/pace.md)

**Debug registers.** Four registers in which the processor compares addresses for you. [More](../debug/hunt.md)

**DWARF.** The format in which compilers describe a program for debuggers. [More](../debug/lines.md)

**Edge-triggered.** `epoll` tells you only when something changes, and not as long as it's true. [More](../runtime/sockets.md)

**epoll.** A list in the kernel of files that you want to hear about. [More](../runtime/waiting.md)

**Fragmentation.** Free memory that nobody can use. [More](../alloc/going-wrong.md)

**Frame.** What one network card sends to another one. [More](../net/wire.md)

**fsync.** Waits until the disk has everything that was written to a file. [More](../store/saved.md)

**Future.** A value that can be asked: "are you done?" [More](../runtime/future.md)

**Group commit.** Several transactions share one wait for the disk. [More](../store/readers.md)

**Heap.** In this book: the pages that belong to one thread. In general, all memory that comes from `malloc`.

**Inlining.** The compiler copies a function into its caller instead of calling it. [More](../debug/lines.md)

**Lost wakeup.** Somebody goes to sleep in the moment in which the news arrives. [More](../runtime/wakers.md)

**LSM tree.** Collects changes in memory and writes them as sorted files, which are merged later. [More](../store/tree.md)

**Mapped and resident.** Addresses that a program may use, and memory that's really there. [More](../alloc/pages.md)

**MSS (maximum segment size).** The largest piece that somebody can take, usually 1,460 bytes. [More](../net/hello.md)

**Nagle's algorithm.** Small pieces wait as long as others are under way. [More](../net/pace.md)

**Namespace.** A part of the system, such as the network, that a program has for itself. [More](../net/wire.md)

**Page cache.** The part of memory in which Linux keeps the files' contents. [More](../store/saved.md)

**Page fault.** The processor finds no memory behind an address, and asks Linux. Usually harmless.

**Page.** For the processor and Linux, 4 KiB. In our allocator, 64 or 512 KiB with blocks of one size.

**Pin.** The promise that a value won't be moved any more. [More](../runtime/future.md)

**Preloading.** `LD_PRELOAD` puts a library in front of all others, so that its functions are found first. [More](../alloc/real-programs.md)

**ptrace.** The system call with which one process holds another. [More](../debug/control.md)

**Race (data race).** Two threads use the same memory at once, at least one of them writes, and nothing orders them.

**Reactor.** The part of a runtime that waits for the world outside. [More](../runtime/sockets.md)

**Round trip.** The time until an answer can be there. [More](../net/loss.md)

**SACK.** Tells the sender exactly which pieces have arrived. We don't have it. [More](../net/stream.md)

**Segment (TCP).** A piece of the stream, with the number of its first byte. [More](../net/hello.md)

**Segment.** 4 MiB that our allocator gets from Linux at once. [More](../alloc/segments.md)

**Sequence number.** Each byte of a connection has one. [More](../net/hello.md)

**Snapshot.** The state of one moment, whatever others change meanwhile. [More](../store/readers.md)

**System call.** A trip from the program to the kernel and back.

**TAP device.** A network card that exists only in software. [More](../net/wire.md)

**Thread-local.** A variable that each thread has for itself. [More](../alloc/threads.md)

**TIME-WAIT.** All is said, and we only wait for late packets. [More](../net/hello.md)

**Torn write.** Only some of the blocks have arrived when the power went. [More](../store/saved.md)

**Transaction.** Several changes that happen all together or not at all. [More](../store/log.md)

**Undefined behaviour.** The program breaks a rule of C, and anything may happen. Often nothing, at first.

**Virtual memory.** Each process has its own addresses, and a table says where they really are. [More](../alloc/pages.md)

**Waker.** With it, somebody can say: ask this task again. [More](../runtime/wakers.md)

**Window.** How much more the other side can take. [More](../net/stream.md)

**Work stealing.** A thread without work takes some from another one. [More](../runtime/threads.md)

**Write-ahead log.** First write down what you are going to do, then do it. [More](../store/log.md)

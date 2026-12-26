# Glossary

**Acquire and release.** A pair of memory orders. Whoever reads something with *acquire* also sees everything that the writer did before its *release*. [More](../alloc/threads.md)

**Alignment.** An address is aligned to 16 if it divides by 16. [More](../start/just-enough-c.md)

**Atomic.** Happens as a whole, so that no other thread can see it half done.

**Class (size class).** All sizes that are rounded up to the same block size. [More](../alloc/segments.md)

**Compare and exchange (CAS).** Writes a value only if the old one is still what you think it is. [More](../start/just-enough-c.md)

**Fragmentation.** Free memory that nobody can use. [More](../alloc/going-wrong.md)

**Heap.** In this book: the pages that belong to one thread. In general, all memory that comes from `malloc`.

**Mapped and resident.** Addresses that a program may use, and memory that's really there. [More](../alloc/pages.md)

**Page.** For the processor and Linux, 4 KiB. In our allocator, 64 or 512 KiB with blocks of one size.

**Page fault.** The processor finds no memory behind an address, and asks Linux. Usually harmless.

**Preloading.** `LD_PRELOAD` puts a library in front of all others, so that its functions are found first. [More](../alloc/real-programs.md)

**Race (data race).** Two threads use the same memory at once, at least one of them writes, and nothing orders them.

**Segment.** 4 MiB that our allocator gets from Linux at once. [More](../alloc/segments.md)

**System call.** A trip from the program to the kernel and back.

**Thread-local.** A variable that each thread has for itself. [More](../alloc/threads.md)

**Undefined behaviour.** The program breaks a rule of C, and anything may happen. Often nothing, at first.

**Virtual memory.** Each process has its own addresses, and a table says where they really are. [More](../alloc/pages.md)

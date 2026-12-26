# Decision Log

What we decided, what else was possible, and why. Newest first.

| Decision | Instead of | Why |
|---|---|---|
| A whole heap waits when its thread ends | giving up single pages | much simpler, and a page's owner never changes. It costs memory if many threads end and few remain |
| Freed blocks go back to their owner | keeping them in the thread that frees | otherwise memory grows without limit if one thread allocates and another frees |
| Two lists: blocks in the page, pages in the heap | one list per heap for all blocks | one message for many blocks, and blocks of a page stay together |
| Pages with one block size, no headers | headers in front of each block | nothing to search, and small blocks waste less |
| Each thread keeps some freed large blocks | returning them at once | without it, a loop with blocks of 66,000 bytes was 600 times slower than with glibc. It can cost 16 MiB for each thread |
| `-z initfirst` | an ordinary library | our fork handlers must be the first in line |
| A map of all segments | trusting each address | a wrong `free` gets a clear message instead of a crash somewhere else |
| The segment is found by clearing bits | a lookup table for each address | one instruction. It costs addresses, and we have plenty |
| Keep the slow `simple.c` | only show the good one | you can't measure a problem that you've deleted |
| C for the allocator | Rust | it must be loaded into any program and may not allocate itself. And reading C is part of the job |
| Fedora in a virtual machine | WSL 2 | an ordinary kernel, no shared folders that root could damage, and snapshots |

# Decision Log

What we decided, what else was possible, and why. Newest first.

| Decision | Instead of | Why |
|---|---|---|
| Whole pages in the log | descriptions of the changes, as in PostgreSQL | recovery is a copy that may be repeated, also after another power cut. The price is 4 KiB for each small change |
| A tree with a log | pages that are never written over (LMDB), or sorted files (RocksDB) | logs and recovery are the heart of PostgreSQL and SQLite, and what one is asked about |
| A page is always written anew | moving bytes around inside of it | much less code, and the whole page goes into the log anyway |
| After an error while saving, no more writes | trying again | Linux reports the error once, and then says that all is well, without the data |
| A checksum with the page's number | none, as in SQLite | damage, and a page at the wrong place, are errors and not wrong data |
| A TCP without I/O and without a clock | reading the card and the time inside of it | a million bad networks in three minutes, and each failure can be repeated |
| `Seq` has no `<` | one that compares by distance, as in smoltcp | nobody can use the wrong one by accident |
| No SACK and no timestamps | what every large system has | half of the code would be about them. The price shows with losses, and the book measures it |
| A private network with `unshare` | a card that root sets up | nothing to install, nothing can break, and all tests run next to each other |
| From Ethernet up | from IP up, or a library for the formats | one layer less that stays a mystery |
| The reactor is always handed over | only if there's more work | a long task would make all timers late, by a whole second in our test. It costs nothing that we could measure |
| A queue with claimed places | the classic Chase-Lev queue | that one reads a place before it knows whether it may, which Rust forbids for normal memory |
| `Wake` for an `Arc` | a table of functions by hand | no `unsafe`, for the price of a second pointer |
| Edge-triggered, registered once | asking for each wait | one system call less for each wait. The price is a number that counts the news |
| Everything by hand on `std` and `libc` | libraries for `epoll` and the queues | wakeups get lost exactly where these parts meet |
| Delve as the real project of Part II | BugStalker, which is in Rust like ours | it takes contributions from outside, and BugStalker merged none in half a year |
| Watchpoints with debug registers only | stepping and comparing | thousands of times faster. The price is four places at most |
| Say `<optimized out>` | show what's in the register | a wrong value is worse than none |
| Rules from `.eh_frame` | frame pointers | these are wrong in optimised code, and nobody would notice |
| `gimli` and `object` decode the files | reading them by hand, or `addr2line` | the meaning is interesting, and the packing isn't. `addr2line` would do the interesting part as well |
| `PTRACE_SEIZE` and `PTRACE_INTERRUPT` | `PTRACE_ATTACH` and `SIGSTOP` | a stop without a signal doesn't disturb the program, and can't be mistaken for another one |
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

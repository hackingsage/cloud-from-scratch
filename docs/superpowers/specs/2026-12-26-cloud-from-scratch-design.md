# A Cloud From Scratch: design

Status: approved by Arul on 2026-12-26. Projects 1 (allocator) and 2 ([debugger](2026-12-26-debugger-design.md)) are built. Project 3, the [async runtime](2026-12-26-runtime-design.md), is built. Project 4, the TCP/IP stack, has [its own design](2026-12-28-net-design.md).

## What and why

One repo with eight systems projects, from a memory allocator up to a virtual machine, plus a book that teaches their
code. It is the systems counterpart of *Inference From Scratch* and *Ultimate Backend Engineer*, and goes below both: into
what they take for granted when they call `malloc`, open a socket or start a process.

**Why, in Arul's words:** "understand systems more, get a job in that, contribute more".

**Decided by Arul:**

- Claude writes all the code and the book. Arul studies it, as in the first two repos.
- The small cloud: these eight connected projects, from allocator to virtual machine, with less depth in each than a specialty would get.

**Everything else here is Claude's proposal**, including the name, the details of each project and all of project 1.

### Goals

- Each project runs, is tested, and makes sense alone. Later ones use earlier ones.
- Each project shows the hard part going wrong (a crash, a race, a lost write) and then fixes it.
- The book assumes basic Rust and Go syntax, and no C. It teaches the C it needs.
- Arul can explain every design choice in an interview. Each project's last chapter has the questions, with folded answers.
- Arul has a path to real contributions: each last chapter also tours the real project that solves the same problem, at a
  fixed version, and shows how to find, build and test a first issue there.
- Every number in the code, README or book was measured, with the machine named.

### Non-goals

- Replacing jemalloc, Tokio, SQLite, Docker or Firecracker. The book compares ours with them honestly.
- Strong isolation of hostile code. Our container and virtual machine are for programs you trust, and the book says so.
- Any processor but x86-64, and any system but Linux.
- Repeating the first two repos: no Raft, message log, cache, SIMD or GPU work.
- Scheduling over several machines, and a web page to manage the cloud.
- Writing Arul's contributions. Claude can explain and review, but the changes sent to other projects are Arul's work.
- Publishing. Everything stays local until Arul says otherwise.

### What would make it a failure

- Eight toys. Each project must do its job for at least one real program that we didn't write.
- Starting project N+1 while project N has missing chapters or failing tests.
- A bug in a root-level test that damages Arul's own files.

## Approaches considered

| | Trade-off | |
|---|---|---|
| A. A small cloud, eight connected projects | Covers what interviews tend to ask, and shows which area Arul likes; less depth per topic | **Picked by Arul** |
| B. One operating system | Deepest understanding, but few beginner jobs, and many exist already | |
| C. One specialty (containers, eBPF, networking) | Closest to cloud infrastructure jobs; skips memory, storage and virtual machines | |

Who writes the code was a separate choice. The others were Arul writing everything, or only the core pieces.

## The eight projects

| # | Folder | Language | What it is | The hard part it teaches | Real program it must work with | Connects to |
|---|---|---|---|---|---|---|
| 1 | `alloc/` | C | A memory allocator that replaces `malloc` | Fragmentation, threads, memory freed by another thread | Python, Git, SQLite | - |
| 2 | `debug/` | Rust | A debugger: breakpoints, stepping, variables, backtraces | `ptrace`, signals, machine code, debug information | mimalloc's stress test | Finds planted memory bugs in programs running on `alloc/` |
| 3 | `runtime/` | Rust | An async runtime: tasks, timers, sockets | Wakeups that get lost, work stealing, `epoll` | `curl` against its example server | Its allocations can go through `alloc/` |
| 4 | `net/` | Rust | A TCP/IP stack on a virtual network card | Lost and reordered packets, congestion | `curl`, `ping`, and Linux's own TCP on the other side | Its connections are `runtime/` sockets |
| 5 | `store/` | Rust | A storage engine: B+tree, write-ahead log, transactions | Crashes halfway through a write, readers next to a writer | `redis-cli`, through a small server | The server runs on `runtime/` |
| 6 | `box/` | Go | A container runtime: pulls an image and runs it isolated | Namespaces, cgroups, layered file systems, container networks | The official PostgreSQL image | Runs PostgreSQL, the ledger API and `store/` |
| 7 | `trace/` | C + Go | A tracer that watches the live kernel with eBPF | The verifier, kernel events at full speed, low overhead | Any running program | Shows each `box/` container's calls, files and connections |
| 8 | `vm/` | Rust | A tiny virtual machine monitor that boots Linux | KVM, guest memory, virtual disk and network card | An unmodified Linux kernel | Boots a `box/` image as a virtual machine |

**The finale:** the ledger API from *Ultimate Backend Engineer* runs in a `box/` container, next to PostgreSQL in another
one that uses `alloc/` as its allocator. `trace/` follows one transfer through the kernel. Then the same ledger image boots
in `vm/`, and the book compares start time, memory and speed. The ledger is written in Go, which has its own allocator, so
`alloc/` serves PostgreSQL only. `net/` stays out of the finale: the containers use Linux's own TCP, and `net/` is compared with it in its own part.

The ledger is built from its public repo at a fixed commit, and its image is put together by a script. The PostgreSQL image may carry an older
C library than our Linux, so `liballoc.so` must also be built to load there. Project 1 tests that by starting a program in
a Debian 12 container.

**Where it stops, to keep the depth even:**

- `debug/`: 64-bit programs built with debug information, with several threads. No remote debugging, no expressions beyond variables and fields.
- `runtime/`: `epoll` first. `io_uring` is one chapter's comparison, not a second backend.
- `net/`: IPv4, ICMP and TCP with retransmission and one congestion algorithm. No IPv6 and no TLS.
- `store/`: one writer at a time, readers on snapshots. Keys and values only, no SQL.
- `box/`: `pull`, `run`, `exec`, `ps`, `stop`, `rm`. Images are pulled from public registries, not built.
- `trace/`: a fixed set of views (system calls, file access, TCP connections, processor time). No query language.
- `vm/`: serial console, block device and network card. No firmware, graphics, snapshots or migration.

Projects 2 to 8 each get their own short design, approved before it is built. This table is direction, not their spec.

## Repo

```
alloc/ debug/ runtime/ net/ store/ box/ trace/ vm/    created when each project starts
tools/                 setup and the safe root runner
book/                  mdBook, one part per project
.github/workflows/     CI and Pages; they first run when the repo is published
README.md  AGENTS.md  CLAUDE.md  LICENSE (MIT)
```

- The local folder stays `D:\Documents\projects\systems`. If it's published, the repo is `cloud-from-scratch`.
- Each project builds on its own. The Rust ones may use `runtime/` as a library by path. Everything else connects through
  programs, files or the network.
- Few dependencies: write by hand what the project teaches, and use a library for the rest. For example, `debug/` parses
  debug information with a library but does its own `ptrace` and unwinding logic, and `trace/` loads its programs with a library.
- Code and book are finished together.

## The book

Title: **A Cloud From Scratch**. Same tools and voice as the first two: mdBook with mermaid, code included from source
files through `ANCHOR` comments, "pause and predict", "common mistake", "what could be different" and "try it" boxes,
exercises with folded solutions, and a link checker.

It opens with How to Read This Book, Setting Up, Just Enough C, and The Big Picture. It ends with a glossary, decision log and
reading list. Expect 5 to 8 chapters per project, about 50 in all. Every project's last chapter is **The Real One**:

1. A guided read of the real project at a fixed version: mimalloc, Delve, Tokio, smoltcp, redb, runc, bpftrace, Firecracker.
   Each project's design confirms its pick, and that it's active and takes outside contributions.
2. What it does that ours doesn't, and why.
3. How to build it, run its tests, and pick a first issue.
4. Interview questions about the topic, with folded answers.

## Working on this laptop

**Linux.** Projects 1 to 7 run in Arul's Fedora virtual machine (Fedora 44, kernel 7.3, VMware Workstation, 8 processors, 16 GB). It replaced an
earlier plan to install Ubuntu in WSL, on 2026-12-26 with Arul's OK. Claude works there over SSH as Arul's normal user, with a key made only for this.

**Root.** Claude has no root access. Project 1 doesn't need any beyond installing packages. When a step needs root, Arul runs the command. How
projects 6 and 7 are tested, which need root all the time, is decided in their designs.

**Protecting files.** The machine shares no folders with Windows, so nothing in it reaches the Windows drives. The snapshot `before-cloud` brings the
machine back to how it was. Arul's own folders are in there too, so tests stay inside `~/cloud-build`.

**The virtual machine project.** Project 8 needs KVM, and Fedora has no `/dev/kvm`, because VMware here runs on top of Windows' Hyper-V. The plan for project 8 is a small
Linux in WSL2, whose published build settings include KVM. **That it works there is not tested**, and can't be before a Linux is installed in WSL. If it doesn't
work, Claude brings Arul the options in project 8's design. eBPF for project 7 does work: `tools/check-bpf.c`
loaded and attached a program on kernel 7.3.6 on 2026-12-26.

**Where files live.** The source is on D:. It's copied to `~/cloud-src` in Fedora for every run, and that copy is never edited. Build output goes to `~/cloud-build`.

**Measurements.** The virtual machine and its virtual disk cost something, so every result says "in a Fedora VM on a Core Ultra 9 185H".
Ours and the real one are always measured in the same run, at least three rounds, with nothing else running. Raw results go in `book/data/`.

## Project 1: the allocator

### What it does

`liballoc.so` replaces the system allocator in an unmodified program:

```bash
LD_PRELOAD=./liballoc.so python3 script.py
```

It exports `malloc`, `calloc`, `realloc`, `free`, `reallocarray`, `aligned_alloc`, `posix_memalign`, `memalign` and
`malloc_usable_size`. With `ALLOC_STATS=1`, it prints on exit how much memory was used, wasted and returned.

### How it works

```
thread  ->  its own heap  ->  page for one size  ->  free blocks
                 ^                    ^
                 |                    +-- blocks freed by other threads wait here
                 +-- pages come from 4 MiB segments, which come from mmap
```

- **Sizes** are rounded up to size classes about 12.5% apart, with every block aligned to 16 bytes. Blocks too large for a page get their own `mmap`.
- **Finding the owner:** segments are aligned to their size, so clearing an address's low bits finds the segment, and from there the page.
- **Threads:** each thread allocates from its own pages without a lock. A block freed by another thread goes onto that page's
  atomic list, and the owner collects it later.
- **A thread that ends** leaves its pages with live blocks behind. Other threads adopt them.
- **Memory goes back** to Linux when a segment is empty, keeping a small reserve so it isn't mapped again at once.
- **`fork`:** the child must be able to allocate, even if another thread was inside the allocator at that moment.
- **Overflow:** size calculations that overflow fail with `ENOMEM`.
- **Misuse:** freeing a pointer that isn't ours, or the same block twice in a row, stops the program with a clear message. The book says
  which mistakes are not caught.

The book gets there in steps. First comes `simple.c`, one free list behind one lock. It works, but it fragments and slows down with every thread. It stays
in the repo, and both problems are measured before the real design fixes them.

### Tests

- **Random programs:** millions of random calls with fixed seeds. Every block is filled with its own pattern and checked, so overlap or
  corruption shows. Also with many threads passing blocks to each other.
- **Real programs:** Python's own tests for a few memory-heavy modules, Git cloning and checking a local repo, and SQLite's shell building and checking a
  database. All with ours preloaded, and with a check that ours was really in use.
- **Edges:** size zero, huge sizes, every alignment, `realloc` up and down, `fork` with busy threads, thousands of short-lived threads.
- **Races:** the same code built under other function names, so that ThreadSanitizer can check it.
- **Planted mistakes:** a missing atomic, a wrong size class and a lost page are put in on purpose, and the tests must catch each one.

### Measured

Speed and peak memory against glibc, jemalloc and mimalloc, with 1, 4 and 16 threads: small blocks, mixed sizes, blocks freed by another
thread, and one real program. The book reports where ours loses.

### Chapters

1. Where Memory Comes From: pages, `mmap`, and a first allocation
2. One Free List: `simple.c`, headers and alignment
3. Watching It Go Wrong: fragmentation and one lock, measured
4. Pages, Segments and Size Classes
5. A Heap for Every Thread: thread-local storage and blocks freed elsewhere
6. Living Inside Real Programs: `LD_PRELOAD`, `fork`, threads that end, misuse
7. Proving It: random tests, planted mistakes and measured results
8. The Real One: mimalloc, a first issue, and interview questions

### Done when

- Everything above works, and all tests pass, including with ThreadSanitizer.
- The eight chapters and the opening chapters are written, the book builds, and its links check out.
- The README's quick start works from a clean clone in a fresh Fedora container.
- An independent review is done, and its important findings are fixed.

## Needed from Arul

- Approval of this design.
- Running the few commands that need root in Fedora. Claude never needs the password.
- A yes before anything is published.

## Left to the builder

File layout, exact size classes and page sizes, the reserve kept per thread, test counts, chapter wording, and tool versions.

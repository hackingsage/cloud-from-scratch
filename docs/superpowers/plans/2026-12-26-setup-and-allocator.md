# Setup and Allocator (project 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A safe Linux workspace on this laptop, a memory allocator in C that replaces `malloc` in real programs, and the book part that teaches it.

**Architecture:** `alloc/simple.c` is a one-lock free list, kept to show what goes wrong. `alloc/alloc.c` is the real one: each thread owns a
heap, a heap owns 4 MiB segments, a segment is cut into pages, and a page holds blocks of one size. A block freed by another thread goes
onto its page's atomic list, and the page then goes onto its heap's atomic "pending" list, which the owner empties when it runs out of blocks.

**Tech Stack:** C11 with GNU extensions, GCC, Make, POSIX threads, Python 3 for test and benchmark scripts, Ubuntu 26.04 in WSL2, mdBook 0.5.4, mdbook-mermaid 0.17.1.

**Spec:** `docs/superpowers/specs/2026-12-26-cloud-from-scratch-design.md`

## Global Constraints

- x86-64 Linux only. `liballoc.so` depends on nothing but the C library, and needs no symbol newer than `GLIBC_2.34`.
- Source stays on D:. Build output, test files and images go under `$HOME/cloud-build` inside Linux.
- Anything that needs root runs through `tools/as-root`. No exception, also not "just once".
- Never install, publish, push or create a remote without Arul's yes. Commits are local.
- Never ask for or type Arul's Linux password. Root commands start from Windows with `wsl -d cloud -u root`.
- Every number in code, README or book was measured, and says "in WSL2 on a Core Ultra 9 185H".
- The book assumes basic Rust and Go syntax, and no C. Voice and boxes follow `Inference Engine/book/src/start/how-to-read.md`.
- Limits on purpose are marked `shortcut: <limit>, <when to upgrade>`.
- Book code comes from source files through `ANCHOR: name` / `ANCHOR_END: name` comments.

## Review Focus

1. Linux refuses more memory: `malloc` returns `NULL` with `ENOMEM`, and the program can free memory and go on. Test in Task 4.
2. One thread only allocates and another only frees, for a long time: memory stays bounded. Test in Task 5.
3. Many worker threads end, and the main thread goes on alone: their free memory is used again, not mapped anew. Test in Task 5.
4. Another library allocates while its thread is shutting down, after our own cleanup ran: no crash. Test in Task 5.
5. A program checks `errno` after calling `free`: `free` hasn't changed it. Test in Task 4.

## Files

| File | Responsibility |
|---|---|
| `tools/as-root` | Runs a command as root with the Windows drives detached |
| `tools/test-as-root` | Proves that it protects them |
| `tools/check-kvm.c`, `tools/check-bpf.c` | Can this machine run projects 7 and 8? |
| `tools/setup.sh` | Installs the packages that project 1 needs |
| `alloc/simple.c` | One free list, one lock |
| `alloc/alloc.c` | The exported functions, small and medium blocks |
| `alloc/segment.c`, `alloc/internal.h` | Segments from `mmap`, the address map, huge blocks; shared types |
| `alloc/stats.c` | `ALLOC_STATS=1` |
| `alloc/Makefile` | `make`, `make test`, `make tsan`, `make real`, `make plant` |
| `alloc/tests/` | `unit.c`, `random.c`, `threads.c`, `real.sh`, `old-libc.sh`, `plant.sh`, `planted/*.patch` |
| `alloc/bench/` | `bench.c`, `run.py` |
| `book/` | The book; raw results in `book/data/` |

---

### Task 1: The Linux workspace and its safety net

**Files:** Create `.gitignore`, `.gitattributes`, `LICENSE`, `CLAUDE.md`, `AGENTS.md`, `tools/setup.sh`, `tools/as-root`, `tools/test-as-root`

**Interfaces, produces:** `tools/as-root COMMAND [ARGS...]`: must be started as root; exits with the command's exit code, or 70 if a Windows drive is still visible.

- [ ] **Step 1:** `git init -b main`. `.gitattributes` is `* text=auto eol=lf`, `LICENSE` is MIT with Arul Tripathi's name, `CLAUDE.md` is `@AGENTS.md`, and
  `AGENTS.md` holds the Global Constraints above and "the person you're helping may have come to learn" from the backend repo. Commit, including the design and this plan.
- [ ] **Step 2: Ask Arul, then install.** Show the exact command, and wait for a yes:

```powershell
wsl --install Ubuntu-26.04 --name cloud --location D:\wsl\cloud --no-launch
```

  Then Arul runs `wsl -d cloud` once to choose a user name and password.
- [ ] **Step 3: Write `tools/test-as-root`**, run as root. It creates a scratch folder on D: that holds one file, and checks that:
  - `tools/as-root touch /mnt/d/<scratch>/new` fails, and `new` doesn't exist afterwards.
  - `tools/as-root rm -rf /mnt/d/<scratch>` leaves the file in place.
  - Started from inside the scratch folder, `tools/as-root sh -c 'echo x > here'` doesn't create `here` on D:.
  - A copy of `hostname.exe` in Linux runs normally, and fails through `tools/as-root`.
  - `tools/as-root sh -c 'exit 7'` exits with 7.
  - With the detaching step skipped (`AS_ROOT_TEST_SKIP=1`), it exits with 70 and never runs the command.
- [ ] **Step 4:** Run it. Expected: fails, because `tools/as-root` doesn't exist.
- [ ] **Step 5: Implement `tools/as-root`** in Bash. Change to `/`, start `unshare --mount --propagation private`, unmount every mount of type `9p`, `drvfs` or
  `virtiofs` in it, cover `/run/WSL` with an empty `tmpfs` and clear `WSL_INTEROP`, look through `/proc/self/mounts` again, then `exec` the command from `$HOME/cloud-build`.
- [ ] **Step 6:** Run `wsl -d cloud -u root -- /mnt/d/Documents/projects/systems/tools/test-as-root`. Expected: all pass. Commit: `Tools: root commands can't reach the Windows drives`.
- [ ] **Step 7: Write and run `tools/setup.sh`** as root (safe to repeat): `build-essential`, `gdb`, `git`, `python3`, Python's test package, `sqlite3`, `libjemalloc2`,
  the mimalloc library, `debootstrap`. Look up the exact package names in Ubuntu 26.04 first. This is the one script that runs outside `as-root`, because it changes the system on purpose. Commit.

### Task 2: Will projects 7 and 8 work here?

**Files:** Create `tools/check-kvm.c`, `tools/check-bpf.c`, `tools/Makefile`

- [ ] **Step 1: `check-kvm.c`:** open `/dev/kvm`, check that the API version is 12, create a machine with one page of memory holding `hlt`, run it in real mode, and
  print `kvm: ok` if the exit reason is `KVM_EXIT_HLT`. Any failure prints the step and `errno`, and exits with 1.
- [ ] **Step 2: `check-bpf.c`:** check that `/sys/kernel/btf/vmlinux` exists, load a tracepoint program of two instructions (`r0 = 0; exit`) with the raw `bpf` system call,
  attach it to `raw_syscalls/sys_enter` through `perf_event_open`, and print `bpf: ok`. No extra library.
- [ ] **Step 3:** Load the `kvm_intel` module, then run both through `tools/as-root`. Expected: `kvm: ok` and `bpf: ok`.
- [ ] **Step 4:** Write the result, with the kernel version, into the design's "What we don't know yet" section, and commit. **If one fails, stop and bring Arul the options before Task 3.**

### Task 3: One free list

**Files:** Create `alloc/Makefile`, `alloc/simple.c`, `alloc/tests/unit.c`, `alloc/tests/random.c`

**Interfaces, produces:**
- Every exported function is defined as `API(name)`. It becomes `name` in the `.so` files, and `a_name` when compiled with `-DALLOC_PREFIXED`, for tests and ThreadSanitizer.
- `make` builds `liballoc.so`, `libsimple.so` and the test programs into `OUT`, default `$HOME/cloud-build/alloc`. Flags: `-std=gnu11 -O2 -g -Wall -Wextra -Werror -fPIC -fno-builtin -ftls-model=initial-exec`.
- `unit [simple|alloc]` and `random [simple|alloc] SEED CALLS`.

- [ ] **Step 1: Write failing tests** in `unit.c`, for both allocators:
  - `test_alignment`: for every size from 0 to 4,096, the address is a multiple of 16.
  - `test_zero_size`: `malloc(0)` twice gives two different addresses that can be freed. `free(NULL)` does nothing.
  - `test_calloc`: a block that was filled with `0xAA` and freed comes back from `calloc` as zeros. `calloc(SIZE_MAX / 2, 3)` gives `NULL` and `ENOMEM`.
  - `test_too_big`: `malloc(PTRDIFF_MAX + 1UL)` gives `NULL` and `ENOMEM`.
  - `test_realloc`: contents survive growing 1 byte to 1 MiB and back in doublings and halvings. `realloc(NULL, n)` allocates. `realloc(p, 0)` frees and returns `NULL`, as glibc does.
- [ ] **Step 2: Write `random.c`:** 10,000 slots; each call picks one and allocates, reallocates or frees it. Sizes are mostly under 512 bytes, sometimes up to 256 KiB, rarely up to 8 MiB. Each block is filled
  with a byte pattern from its slot and generation, checked before every free and realloc. A failure prints seed and call number.
- [ ] **Step 3:** Run `make test`. Expected: doesn't build, `simple.c` is missing.
- [ ] **Step 4: Implement `simple.c`:** 16-byte headers, first fit, neighbours joined on free, 1 MiB steps from `mmap`, one `pthread_mutex_t`. The aligned functions return `ENOMEM`,
  marked as a shortcut: it exists to be measured, not used.
- [ ] **Step 5:** Run `make test`, with `random simple` for seeds 1 to 20 and a million calls each. Expected: all pass. Commit: `Allocator: one free list behind one lock`.

### Task 4: Segments, pages and size classes, for one thread

**Files:** Create `alloc/internal.h`, `alloc/segment.c`, `alloc/alloc.c`. Modify `Makefile`, `tests/unit.c`

**Interfaces, produces (`internal.h`):**
- `#define SEGMENT_SIZE (4UL << 20)`; small pages are 64 KiB for blocks up to 8 KiB, medium pages 512 KiB for blocks up to 64 KiB. Anything larger, or aligned to more than 64 KiB, is a huge block with its own segment.
- `unsigned size_class(size_t size)` and `size_t class_size(unsigned c)`: steps of 16 up to 128, then 8 steps per doubling up to 65,536, which makes 80 classes.
- `struct page { struct block *free; _Atomic(struct block *) remote; struct page *_Atomic pending_next; struct page *next, *prev; struct heap *heap; uint32_t block_size, capacity, carved; _Atomic uint32_t used; uint8_t cls; }`
- `struct segment { size_t mapped; enum kind { SMALL, MEDIUM, HUGE } kind; struct heap *heap; uint32_t pages_used; struct segment *next, *prev; struct page pages[64]; }`, stored in the segment's first page
- `struct heap { struct page *pages[80]; struct segment *segments; _Atomic(struct page *) pending; struct heap *next_idle, *next_all; }`
- `struct segment *segment_new(enum kind kind, size_t bytes, size_t align)`, `void segment_free(struct segment *s)`, `struct segment *segment_of(void *p)` (`NULL` if the address isn't ours)

**Decisions:**
- A segment is mapped 4 MiB too large, and the unaligned ends are unmapped. A bitmap with one bit per 4 MiB of the 47-bit address space (4 MiB of untouched zero memory) records which segments are ours, so `segment_of` is safe for any address.
- Alignments up to 64 KiB use the next power-of-two class, whose blocks are naturally aligned. Alignments up to 2 MiB are huge blocks. Larger ones return `ENOMEM`, marked as a shortcut.
- Blocks are carved from a fresh page as needed, so untouched memory stays untouched.
- An empty page goes back to its segment unless it's the only one of its class. An empty segment is unmapped, except one per heap.
- `realloc` keeps the block if the new size fits and fills at least half of it. Otherwise it copies.

- [ ] **Step 1: Write failing tests** (`unit alloc`), besides all of Task 3's:
  - `test_classes`: for every size from 1 to 65,536, `class_size(size_class(n)) >= n`, no smaller class fits, and above 128 bytes at most 12.5% is wasted.
  - `test_aligned`: every power of two from 16 to 2 MiB, with sizes 1, 100, 5,000 and 3 MiB, through `aligned_alloc`, `posix_memalign` and `memalign`. An alignment that isn't a power of two gives `EINVAL`.
  - `test_usable_size`: at least the requested size, and all of it can be written.
  - `test_out_of_memory`: with `setrlimit(RLIMIT_AS)` 64 MiB above the current use, allocate 1 MiB blocks until `NULL` with `ENOMEM`; free half; allocation works again.
  - `test_errno`: `errno = 1234`, then free one small and one huge block. It's still 1234.
  - `test_memory_returns`: allocate and free 512 MiB of 1,000-byte blocks. Resident memory ends less than 16 MiB above the start.
  - `test_misuse`, each in a child process that must end with `SIGABRT` and the message on stderr: `alloc: free of an address that isn't ours`, `alloc: free of the middle of a block`, `alloc: block freed twice`.
- [ ] **Step 2:** Run and see them fail.
- [ ] **Step 3:** Implement with a single static heap. Messages are written with `write(2)`, never `printf`, which could allocate.
- [ ] **Step 4:** Run `make test`, with `random alloc` for seeds 1 to 20 and a million calls each. Expected: all pass. Commit: `Allocator: segments, pages and size classes`.

### Task 5: A heap for every thread

**Files:** Modify `alloc/alloc.c`, `alloc/Makefile`. Create `alloc/tests/threads.c`

**Interfaces, consumes:** the structs of Task 4. **Produces:** `struct heap *heap_get(void)`, `void heap_retire(void *heap)` (the thread-exit callback), `void heap_collect(struct heap *h)`, `make tsan`.

**The rule for a block freed by another thread.** This order is the part that's easy to get wrong:

```
freeing thread:  push the block on page->remote
                 if the list was empty before: push the page on heap->pending
owner:           take all of heap->pending
                 for each page: read pending_next FIRST, then take all of page->remote, then free those blocks locally
```

Once `page->remote` is taken, another thread may push the page onto `pending` again and overwrite `pending_next`. A page can't disappear in between, because its remote blocks still count as used.

**Threads that end:** `heap_retire` collects, returns empty segments, and puts the whole heap on a locked idle list. A new thread takes an idle heap before it makes one. A thread that needs a
new segment first collects one idle heap, so its empty segments go back. Heaps are never freed, so `page->heap` is always valid.

**`fork`:** `pthread_atfork` holds the idle list's lock (a recursive one) across the fork. The child gives up the heaps of threads that no longer exist, marked as a shortcut: their free memory is lost to the child.

- [ ] **Step 1: Write failing tests** in `threads.c`:
  - `test_pass_around`: 16 threads allocate, fill, and hand blocks to random other threads, which check and free them. 20 million blocks.
  - `test_producer_consumer`: one thread only allocates and one only frees, 50 million blocks with at most 10,000 alive. Resident memory stays under 64 MiB.
  - `test_short_threads`: 20,000 threads, 16 at a time, each leaving 10 blocks for the main thread to free. Resident memory at the end is at most 1.5 times that after the first 1,000.
  - `test_burst_then_alone`: 16 threads each allocate and free 32 MiB, and end. The main thread then allocates 256 MiB. That's half of what the workers used, so peak resident memory (`VmHWM`) grows by less than 16 MiB.
  - `test_late_allocation`: a `pthread_key_t` destructor that allocates and frees, and sets its own key again until the last round. No crash.
  - `test_fork_busy`: 8 threads allocate without pause while the main thread forks 500 times. Each child allocates 1,000 blocks, frees them, and exits with 0 within 5 seconds.
- [ ] **Step 2:** Run and see them fail with the single heap.
- [ ] **Step 3:** Implement. A thread without a heap that only frees doesn't make one: everything it frees is remote.
- [ ] **Step 4:** Run `make test`, then `make tsan` (the prefixed build with `-fsanitize=thread`, `threads` at a tenth of the counts). Expected: all pass, no ThreadSanitizer report. Commit: `Allocator: a heap for every thread`.

### Task 6: Inside real programs

**Files:** Create `alloc/stats.c`, `alloc/tests/real.sh`, `alloc/tests/old-libc.sh`. Modify `Makefile`

**Interfaces, produces:** with `ALLOC_STATS=1`, one line on stderr at exit: `alloc: peak <KiB> KiB mapped, <KiB> KiB in blocks at exit, <KiB> KiB held but not in blocks, <KiB> KiB returned`

- [ ] **Step 1: Write failing `real.sh`.** Each program runs with `LD_PRELOAD` and `ALLOC_STATS=1`, and the test fails if the line above is missing, because then ours wasn't in use.
  - Python: `PYTHONMALLOC=malloc python3 -m test test_json test_dict test_list test_re test_threading`.
  - Git: clone this repo locally, `git fsck --full` and `git gc`; exit code 0, and `git rev-parse HEAD` equals the original's.
  - SQLite: insert 500,000 rows, make an index, and `pragma integrity_check` prints `ok`.
- [ ] **Step 2: Write failing `old-libc.sh`:** `objdump -T liballoc.so` shows no version above `GLIBC_2.34`. Then, through `tools/as-root`, make a minimal Debian 12 in `$HOME/cloud-build/debian12` with `debootstrap` (once), copy `liballoc.so`
  in, and run `perl -e 'print "ok"'` in it with `chroot`, ours preloaded and the stats line present.
- [ ] **Step 3:** Run and see them fail. **Step 4:** Implement `stats.c`. It walks all heaps at exit and formats numbers itself. Fix what the real programs find, with a test in `unit.c` or `threads.c` for each.
- [ ] **Step 5:** Run `make real`. Expected: all pass. Commit: `Allocator: runs Python, Git and SQLite`.

### Task 7: Do the tests notice?

**Files:** Create `alloc/tests/plant.sh`, `alloc/tests/planted/*.patch`

- [ ] **Step 1:** Write one patch for each planted mistake: `remote` pushed without an atomic operation; `pending_next` read after `remote` is taken; `size_class` one too small at a doubling; a page never put back after it was full;
  the thread-exit callback missing; the fork handler missing; the `calloc` clearing skipped.
- [ ] **Step 2:** `plant.sh` applies each patch to a copy in `$HOME/cloud-build/plant`, never to the source. It runs `make test` and, if that passes, `make tsan`, with a 5-minute limit for each. It prints which test caught the mistake, and
  exits with 1 if any wasn't caught. Afterwards it checks that no process it started is left.
- [ ] **Step 3:** Run it three times. Expected: every mistake caught all three times. If one isn't, improve the tests, not the patch. Commit: `Allocator: planted mistakes are caught`.

### Task 8: Measured

**Files:** Create `alloc/bench/bench.c`, `alloc/bench/run.py`, `book/data/alloc-bench.txt`

**Interfaces, produces:** `bench MODE THREADS SECONDS` prints operations per second and peak resident memory. It calls plain `malloc` and `free`, and the allocator is chosen with `LD_PRELOAD`.

- [ ] **Step 1:** Modes: `small` (16 to 128 bytes), `mixed` (16 bytes to 32 KiB, 10,000 alive per thread), `remote` (each block freed by the next thread). Every mode touches the memory it gets.
- [ ] **Step 2:** `run.py` runs glibc, jemalloc, mimalloc, `libsimple.so` and `liballoc.so` with 1, 4 and 16 threads, 5 rounds, in a changing order within each round. The real program is SQLite's work from Task 6, timed. It writes every raw
  number, the kernel, the CPU and the versions to `book/data/alloc-bench.txt`, and prints medians with lowest and highest.
- [ ] **Step 3:** List the running processes, close what doesn't belong, and run it. If a number looks too good or varies by more than 2 times, find out why before using it.
- [ ] **Step 4:** If ours is more than 3 times slower than glibc anywhere, profile and fix the cause, run `make test tsan real plant` again, and measure everything again. Report what stays slower. Commit: `Allocator: measured`.

### Task 9: The book opens

**Files:** Create `book/book.toml`, `book/src/SUMMARY.md`, `book/src/README.md`, `book/src/start/{how-to-read,setup,just-enough-c,big-picture}.md`, `book/src/appendix/{glossary,decisions,reading}.md`. Copy `check_links.py`,
`mermaid.min.js` and `mermaid-init.js` from `../backend/book/`

- [ ] **Step 1:** `book.toml` as in the backend repo, with the title `A Cloud From Scratch` and no repository links until publishing.
- [ ] **Step 2:** Write the four opening chapters. *Setting Up* gives the Task 1 steps and says why `as-root` exists. *Just Enough C* covers pointers, structs, casts, the preprocessor, undefined behaviour and `_Atomic`, each next to its Rust or Go
  counterpart, with every example compiled. *The Big Picture* shows the eight projects and the finale, and marks what exists.
- [ ] **Step 3:** Run `python book/check_links.py` and `mdbook build book`. Expected: no errors. Commit: `Book: opening chapters`.

### Task 10: The allocator's chapters

**Files:** Create `book/src/alloc/{pages,one-list,going-wrong,segments,threads,real-programs,proof,the-real-one}.md`. Modify `SUMMARY.md`, the appendix, and the source files' `ANCHOR` comments

- [ ] **Step 1:** Write chapters 1 to 7 with the spec's titles, in its order. Each has a "pause and predict", a "common mistake", a "what could be different", a "try it", and exercises with folded solutions. *Watching It Go Wrong* uses numbers from
  Task 8. *Proving It* says where ours loses.
- [ ] **Step 2:** Write *The Real One* about mimalloc `v3.7.3`, linking to code at that tag only. It tours page, segment and cross-thread free, says what theirs has that ours lacks, builds it and runs its tests (follow the commands first), and shows how to
  pick a first issue, including the contributor agreement (CLA) that Microsoft asks for. It ends with ten interview questions with folded answers.
- [ ] **Step 3:** Try every command, exercise answer and "if you change this" claim. Correct what isn't true.
- [ ] **Step 4:** Run the link check and the build. Commit: `Book: the allocator`.

### Task 11: README, CI and an independent review

**Files:** Create `README.md`, `.github/workflows/ci.yml`, `.github/workflows/pages.yml`. Modify `AGENTS.md`

- [ ] **Step 1:** `README.md` has the table of eight projects with their status, the quick start, what the allocator does and its measured numbers. `AGENTS.md` gets the check commands and an "easy to get wrong" list, starting with the order in Task 5.
- [ ] **Step 2:** `ci.yml` runs `make test tsan real` and the book checks on `ubuntu-latest`. `pages.yml` is the backend repo's. Neither runs before the repo is published, and the README doesn't claim otherwise.
- [ ] **Step 3:** With Arul's yes, install a second, empty Ubuntu named `cloud-clean` on D:, clone the repo there and follow the README and *Setting Up* word for word. Fix what doesn't work. Ask Arul before deleting it.
- [ ] **Step 4:** A fresh reviewer who hasn't seen this work reads code, tests and chapters against the design. Fix every important finding, with a test where code was wrong. Run `make test tsan real plant` and the book checks one last time.
- [ ] **Step 5:** Commit: `Allocator: README, CI and review fixes`. Tell Arul what's done, what stays slower or limited, and ask about publishing. Project 2 starts with its own short design.

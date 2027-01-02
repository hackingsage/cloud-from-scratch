# Notes for AI coding agents

Eight systems projects, from a memory allocator to a virtual machine, and a book (`book/`) that explains their code.
Designs and plans are in `docs/superpowers/`.

## The person you're helping may have come to learn

- If they didn't say whether they want a change done or want to learn to do it, ask once, at the start.
- If they want to learn: name the book chapter, give a hint before a solution, and leave them the central part to write.

## Rules

- x86-64 Linux only. Build output, test files and images go under `~/cloud-build`. Tests touch nothing else in the user's home.
- Avoid root. If a step needs it, say so and let the owner run it.
- Never install, publish, push or create a remote without the owner's yes. Never ask for or type a password.
- Limits on purpose are marked `shortcut: <limit>, <when to upgrade>`. They aren't bugs.
- The book includes code from the source files, between `ANCHOR: name` and `ANCHOR_END: name` comments. Keep them, and if you change code inside
  one, correct the chapter that includes it.

## Checks

```
cd alloc && make && make test && make tsan    # a minute; needs GCC and libtsan
cd alloc && make real                         # needs git, sqlite3, Python with its test package, Podman and the network
cd alloc && make plant                        # after every change of alloc/*.c or its tests; some minutes
cd debug && cargo test                        # a minute; needs GCC, GDB, and make for ../alloc
cd debug && cargo fmt --check && cargo clippy
bash debug/tests/plant.sh ~/cloud-build/debug-plant                           # after changes in debug/; 11 minutes
bash debug/tests/real.sh debug/target/debug/debug ~/cloud-build/mimalloc      # needs mimalloc 3.7.3 (book, Part I)
bash debug/tests/every_address.sh debug/target/debug/examples/where PROGRAM   # after changes in lines.rs
cd runtime && cargo test && cargo fmt --check && cargo clippy --all-targets   # half a minute
cd runtime && RUSTFLAGS="--cfg every_order" cargo test --release --lib every_order    # after changes in task, queue, idle or channel
bash runtime/tests/real.sh HYPER_SERVER LIBALLOC DEBUG                        # three programs that must be built first, see its head; 2 minutes
bash runtime/tests/plant.sh ~/cloud-build/runtime-plant                       # after changes in runtime/; some 20 minutes
cd net && cargo test --release && cargo fmt --check && cargo clippy --all-targets   # a minute; needs curl, ping, tc and tcpdump, and no root
bash net/tests/plant.sh ~/cloud-build/net-plant                               # after changes in net/; some 18 minutes
cd store && cargo test --release && cargo test --test strange && cargo fmt --check && cargo clippy --all-targets   # needs redis-cli
cd store && STORE_SEEDS=1000000 cargo test --release --test power             # after changes in log.rs or pages.rs; 3 minutes
bash store/tests/plant.sh ~/cloud-build/store-plant                           # after changes in store/; some 22 minutes
gcc -std=gnu11 -Wall -o /tmp/c book/code/just_enough.c && /tmp/c
python3 book/check_links.py && mdbook build book
```

## Easy to get wrong

- **In `heap_collect`, `pending_next` is read before `remote` is emptied.** The other order loses pages, or loops forever.
- **`free_remote` pushes the block first, and the page second**, and only if the list was empty. The block counts as used until its owner
  collects it, and that keeps the page and the segment alive.
- **Nothing in `alloc/*.c` may call something that allocates.** No `printf`. In `heap_get`, `my_heap` is set before `pthread_setspecific`.
- **The library is linked with `-z initfirst`**, or `fork` can hang with other libraries' handlers (`tests/forks.c`). So `start` runs before the C
  library knows the environment: no `getenv` there.
- **`free` never changes `errno`.** `segment_free` takes care of it.
- **A reused large block isn't zero.** `calloc` looks at `used_before`.
- **Every exported function must exist in both allocators.** A block from glibc's `memalign` must never reach our `free`.
- **No symbol newer than `GLIBC_2.34`.** `make real` checks it.
- **`tests/planted/*.patch` are changes of `alloc.c` and `internal.h`.** If one doesn't apply any more, make it again. A mistake that isn't
  caught needs a better test, not another patch.
- **In `debug/`, only `process.rs` calls `ptrace`**, and it waits for *all* children of the process. So a test that uses the library directly
  gets a file of its own.
- **Never show a value that isn't certain.** `Where::Gone` and `<optimized out>` are right answers. Nothing may turn them into a zero.
- **A thread that stands at a breakpoint's address has not always hit it.** `Thread::reported` knows. Don't replace it by a look at `rip`.
- **Linux throws away a signal that we hand over at any stop that isn't about a signal.** `Thread::at_signal` knows, and `restart` sends a
  `SIGSTOP` of our own to get such a stop. None of those may be left when we detach, or the program stops for good.
- **A size that nobody knows is `None`, never 0.** Otherwise all rows of `int m[n][n]` look like the first.
- **After `exec`, no address of the old program means anything.** Compare `generation` before you take a breakpoint out.
- **Nothing from a file or from the program may cause a panic:** no `unwrap`, no indexing, no unchecked arithmetic. `tests/strange.rs` looks for them.
- **In `runtime/`, `wake` writes the state even if nothing changes.** Without that, the next run may not see the news.
- **First announce, then look again:** in `lie_down`, `poll_file`, `change` and `Send::poll`. Never swap the two, and keep the `fence`s in `idle.rs`.
- **Waiting costs no budget:** whatever returns `Pending` by itself calls `give_back`, or a task that waits for 129 things never sleeps.
- **`try_hold` uses `then`, not `then_some`.** The latter opens the reactor for others.
- **Whoever is woken for one free place and is dropped must pass the wakeup on** (`Send::drop` in `channel.rs`).
- **Wakers are never dropped or called under a lock.** That may run somebody's code.
- **Tests of the runtime that could hang run inside of `within`**, those that look at the whole process inside of `alone`.
- **In `net/`, sequence numbers are only compared through `Seq`.** It has no `<` on purpose.
- **Nothing in `net/src/wire/` indexes into bytes from outside.** `Reader` gives `None` instead.
- **A connection never looks at a clock and never does I/O.** Everything that needs the time gets `now`. `tests/common/world.rs` depends on it.
- **A window that was promised is never taken back** (`edge`), and the first missing piece is never refused, however full the inbox is.
- **Whoever waits for space must ask for it now and then**, with an old number and no data. The message "I have space again" can get lost.
- **Never send a number that they haven't allowed**, in no way, also not in a repeated segment. They'd throw away all our confirmations from then on.
- **A new confirmation always brings a new window**, also in a segment with a lower number that only fills a gap.
- **Only a new measurement ends the doubling** of the waiting time, a confirmation doesn't.
- **A closed connection still has unread data.** Only the program may throw it away. But its ports are free for a new one.
- **Reading is no news, and neither is a look at a connection that has nothing to send** (`settle`). Otherwise, whoever waits wakes itself forever.
- **Tests that need a network run inside of `in_network`**, each in one of its own. `NET_SUDO=1` for machines that don't allow that to normal users.
- **In `store/`, nothing is confirmed or shown to a reader before the disk has it**, also not what was found when opening. Opening writes the log
  once more before it saves it: after an error, Linux says "saved" without having saved.
- **The order of saving in `pages.rs` is the whole point** (table in the book, `store/log.md`). Each `save` there is needed, also if all tests stay
  green without it. Then a test is missing.
- **After any error while writing or saving, the store takes no more writes.** Never try again.
- **Clearing copies nothing that's newer than the oldest view**, and the log begins again only if nobody needs it. Whoever reads an entry holds
  `entries`.
- **All files go through `disk.rs`.** Otherwise, `tests/power.rs` can't cut the power.
- **If a power cut test fails, look first whether the simulated disk did something that a real one can't.** That was the case three times.
- **A single `fdatasync` can take 30 seconds** on a virtual disk that loses an interrupt (`journalctl -k | grep "completion polled"`). So time limits in
  tests are in minutes, and `store/bench` leaves out what was hit by it.
- **`functions_at` differs from GDB on purpose** in 3.6% of the addresses in mimalloc. Its comment says why.
- **Fedora's mimalloc package doesn't replace `malloc`.** `bench/run.py` stops if an allocator isn't really in use. Keep that check.

## Claims need measurements

Never write a number in code, README or book that you didn't measure. Say which machine. Look at the list of running processes first, run
at least three rounds, and report what was slower too. Raw results are in `book/data/`.

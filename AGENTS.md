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
- **Fedora's mimalloc package doesn't replace `malloc`.** `bench/run.py` stops if an allocator isn't really in use. Keep that check.

## Claims need measurements

Never write a number in code, README or book that you didn't measure. Say which machine. Look at the list of running processes first, run
at least three rounds, and report what was slower too. Raw results are in `book/data/`.

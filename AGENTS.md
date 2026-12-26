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

## Claims need measurements

Never write a number in code, README or book that you didn't measure. Say which machine. Look at the list of running processes first, run
at least three rounds, and report what was slower too. Raw results are in `book/data/`.

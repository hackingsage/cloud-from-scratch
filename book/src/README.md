# A Cloud From Scratch

You call `malloc`, open a socket, run `docker run`, rent a virtual machine. Each of these does an enormous amount of work that you never see. In this book we build a small version of all of it, one layer at a time, until a small cloud runs on your own laptop.

It's the third book in a row. [Inference From Scratch](https://hackingsage.github.io/inference-engine) built the program that runs a language model. [Ultimate Backend Engineer](https://hackingsage.github.io/ultimate-backend-engineer) built the services around one. This one goes *below* both of them. You don't need to have read them.

## Who this is for

You can read basic Rust and Go. You've heard of processes, threads and TCP, perhaps in a course, but you've never written the thing behind them. You don't need to know C: [Just Enough C](start/just-enough-c.md) teaches what we use.

## What's built

| Part | Project | Language | Status |
|---|---|---|---|
| I | Memory allocator | C | **built** |
| II | Debugger | Rust | **built** |
| III | Async runtime | Rust | **built** |
| IV | TCP/IP stack | Rust | **built** |
| V | Storage engine | Rust | **built** |
| VI | Container runtime | Go | planned |
| VII | eBPF tracer | C and Go | planned |
| VIII | Tiny virtual machine | Rust | planned |

## Three promises

1. **It works for real.** Each project has to do its job for a program that we didn't write. Our allocator runs Python, Git and SQLite. Our debugger looks into mimalloc's stress test. Our runtime carries `hyper`, with 10,000 connections. Our TCP talks to `curl`, and Linux doesn't notice.
2. **You'll see it fail first.** Before each good solution comes the simple one, and we watch it break.
3. **Every number was measured**, in a Fedora virtual machine on a laptop with a Core Ultra 9 185H. The raw data is in the repository, also where ours loses.

Each part ends with **The Real One**: a tour of the project that the world uses for this, how to find a first contribution there, and the questions you may hear in an interview.

Start with [How to Read This Book](start/how-to-read.md).

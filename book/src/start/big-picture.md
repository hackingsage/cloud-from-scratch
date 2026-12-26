# The Big Picture: Eight Projects, One Small Cloud

Think of what happens when you rent a small server and start a program in a container on it. From the bottom up:

```mermaid
flowchart BT
    VM["virtual machine (8)<br/>pretends to be a computer"] --> K["Linux"]
    K --> BOX["container runtime (6)<br/>pretends to be alone on it"]
    T["tracer (7)<br/>watches the kernel"] -.-> K
    BOX --> APP["your program"]
    APP --> A["memory allocator (1)"]
    APP --> R["async runtime (3)"]
    R --> N["TCP/IP (4)"]
    APP --> S["storage engine (5)"]
    D["debugger (2)"] -.-> APP
```

The memory allocator and the debugger exist so far. The book grows with the projects.

## The finale

At the end, the ledger from *Ultimate Backend Engineer* runs in our container, next to PostgreSQL in another one, and PostgreSQL uses our memory allocator. Our tracer follows a single transfer through the kernel. Then the same ledger starts in our virtual machine, and we compare.

(The ledger itself is written in Go. Go brings its own memory allocator, and never calls `malloc`. That's why PostgreSQL gets ours.)

## How systems engineers think

Four questions come back in every part. Try them on anything you read:

1. **Who owns this?** Which thread may touch it, and who gives it back?
2. **What does it cost?** Count the trips: to memory, to the kernel, to another processor.
3. **What if it stops right here?** Between any two lines, another thread can run, or the power can fail.
4. **How would I know?** If it's wrong, does anything tell me?

The allocator is a good place to start, because it's small, it sits under everything, and the first two questions are the whole story.

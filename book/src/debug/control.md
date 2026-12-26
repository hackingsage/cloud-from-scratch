# Taking Control

> **Source:** `debug/src/process.rs` · **You'll learn:** how one program can hold another, what a "stop" is, how to read a stranger's memory and registers, and how to let go without leaving a trace.

`printf` shows you what you thought of beforehand. A **debugger** answers the questions that you only have once something has gone wrong. In this part we build one, for C programs. At the end, it will find the line that overwrites somebody else's memory, in a program that runs on the allocator from Part I.

It looks like magic from outside. One process stops another, looks into its private memory, and lets it go on. In Part I we learned that every process lives in its own world. So who allows that?

## One system call

The kernel does. The call is `ptrace`, and it's from the 1970s. A debugger is a process that says "tell me about everything that this one does".

```bash
cd debug
cargo build --release
gcc -g -o /tmp/hello tests/programs/hello.c
./target/release/debug /tmp/hello
```

(`-g` tells GCC to write down everything that it knows about the program. We'll need that from the third chapter on.)

```text
> start
before the first instruction
> registers
rax   0x38              56
rbx   0x0               0
...
rsp   0x7fff6e377630    140735042516528
rip   0x400380          4195200
> memory $rip 16
0x400380: f3 0f 1e fa 31 ed 49 89 d1 5e 48 89 e2 48 83 e4  ....1.I..^H..H..
> disassemble
0x400380  endbr64
0x400384  xor %ebp,%ebp
0x400386  mov %rdx,%r9
...
```

Those sixteen bytes *are* the first five instructions, and most of the sixth. `rip` says which one comes next, and `rsp` where the stack ends. That's all that a processor knows about a program. No function, no line, no variable. Everything else in this part is about getting from these numbers back to what somebody wrote.

> [!TIP]
> **Try it**
>
> `help` lists all commands, and the beginning of a word is enough: `c` for `continue`, `reg` for `registers`. Leave with `quit`.

## Holding on

> [!IMPORTANT]
> **Pause and predict**
>
> We want to stop the program *before* its first instruction. We start it with `fork` and `exec`, as every shell does. What's the problem?

It's a race. After `fork`, the child runs at once, and may be done before we've said "stop". So the child waits for us, by stopping *itself*:

```rust
{{#include ../../../debug/src/process.rs:start}}
```

The child raises `SIGSTOP`, we take hold of it (`PTRACE_SEIZE`), and then we wake it up. From here on, Linux stops it for us at each important event. The first one is `exec`, when the new program has just been loaded.

Look at the comment above everything else: *everything that needs memory happens before the fork*. You know why, from Part I. After `fork`, somebody else may hold a lock that nobody will ever open.

## Stops

A program that we hold is in one of two states: it runs, or it stands still. We can only look at it when it stands still. And we find out about a stop from `waitpid`, the same call with which a shell waits for its children.

What does Linux tell us? The number of the thread, and a small number that says why:

| It stopped because | We do |
|---|---|
| it's about to get a signal | see below |
| a new thread was born | hold that one too, and let both go on |
| it called `fork` or `exec` | a lot, in the chapter about [threads](hunt.md) |
| we asked it to | what we wanted |

It isn't always one stop at a time. With sixteen threads, there may be sixteen. So `process.rs` turns each into an `Event`, or deals with it silently, and keeps the events in a line.

## Signals

A signal is how Linux says "something has happened to you". A bad address gives `SIGSEGV`, and Ctrl+C gives `SIGINT`. If a debugger holds the program, **the debugger hears about each signal first**, and decides whether the program gets it.

```text
> run
thread 1 got SIGSEGV at 0x8: main () at crash.c:2
      1  int main(void) {
->    2      *(volatile int *)8 = 1;
> continue
killed by SIGSEGV
```

This is the best moment to look at a crash. The program is about to die, but it hasn't yet. Everything is still there.

```rust
{{#include ../../../debug/src/process.rs:signal}}
```

The upper half deals with `SIGTRAP`, the signal that we cause ourselves. That's the next chapter. Below it, all others go into a queue, and are passed on when the program continues. That's harder than it sounds, as [the hunt](hunt.md) will show.

> [!WARNING]
> **Common mistake: swallowing signals**
>
> If you forget to pass a signal on, the program behaves differently under the debugger than without it. A timer never fires, or a crash becomes an endless loop, because the same bad instruction is tried again and again. It's a debugger's first duty not to change what it looks at.

## Reading a stranger's memory

Registers come from `ptrace`. For memory, there's something nicer. Linux shows each process as a folder, and the file `/proc/PID/mem` *is* its memory. Byte 4,195,200 of the file is the byte at address 4,195,200. Reading is `read`, and writing is `write`. If you hold the process, you may even write to its code, which it can't do itself.

Who may hold whom? You may only hold processes that are yours. Many systems are stricter and only allow it for your own children. Then `debug -p PID` tells you about `ptrace_scope`. On Fedora it's allowed.

## Letting go

Our tests join a program that sleeps for two seconds, look around, and leave. The program checks afterwards whether it has really slept for two seconds without a disturbance. If we had stopped it with a signal, its sleep would have ended early. `PTRACE_INTERRUPT` stops a thread *without* one, and Linux simply continues the sleep.

It isn't perfect. A few system calls can't be continued. If a program waits in `epoll_wait` while we join it, the call returns early, with the error `EINTR`. I tried it. Servers wait there all the time, and a good one checks for that error and calls again. `man 7 signal` has the list of such calls.

And if we crash ourselves? A program that we started ends with us, because we asked for that with `EXITKILL`. One that we joined lives on. That's a promise that's hard to keep, as you'll see in the next chapter.

> [!NOTE]
> **What could be different**
>
> - **`PTRACE_TRACEME` and `PTRACE_ATTACH`** are the older way, and most tutorials show it. There, stopping a thread takes a `SIGSTOP`, and you can't tell yours from somebody else's.
> - **A small server in between.** GDB and LLDB can put the part that holds the program onto another machine. Then the debugger only sends messages. That's how you debug a phone.
> - **Looking from inside the kernel**, without stopping anything. That's eBPF, and Part VII.

## Exercises

1. Start `/tmp/hello`, type `start`, and then `process`. In a second terminal, look at `/proc/PID/status` for that number. What do the lines `State` and `TracerPid` say?
2. `strace` shows all system calls of a program, and it uses `ptrace` too. What happens if you run `strace -p PID` on the program that our debugger is holding? Predict, then try.
3. Why do we set `SIGPIPE` back to its default in the child? What would `yes | head -1` do in a shell that forgot it?

<details>
<summary><b>Solutions</b></summary>

1. `State: t (tracing stop)`, and `TracerPid` is the number of our debugger. Some programs look at that line to find out whether they're being watched.
2. "Operation not permitted": a process can have only one that holds it.
3. Rust programs ignore `SIGPIPE`, and children inherit that. `yes` writes forever. It ends because `head` closes the pipe and `SIGPIPE` kills it. Without the signal, it would get an error from each `write` instead, and a program that doesn't check for errors would never end. (`yes` does check. Many others don't.)

</details>

# Setting Up Your Machine

This book needs **Linux on an x86-64 processor** (Intel or AMD). Later parts talk to the kernel so directly that nothing else will do.

## Where to run Linux

- **In a virtual machine**, with VMware, VirtualBox or Hyper-V. That's what I use, with Fedora 44, 8 processors and 16 GB of memory. For the first part, 2 processors and 4 GB are enough.
- **Directly on your computer**, if you have Linux anyway.
- **In WSL 2 on Windows.** It should do for Part I. I haven't tested it.

> [!TIP]
> **Take a snapshot first**
>
> If you use a virtual machine, take a snapshot now. Later parts load code into the kernel and run a lot as root. A snapshot turns a disaster into two minutes of waiting. Shut the machine down before you take it: then its memory needn't be saved too, and it's done almost at once.

## What to install

On Fedora:

```bash
sudo dnf install gcc make git gdb perf sqlite python3-test jemalloc cmake gcc-c++
```

From Part II on, you need [Rust](https://rustup.rs), 1.100 or newer.

On Ubuntu or Debian: `sudo apt install gcc make git gdb sqlite3 podman`. Python's own tests, which `make real` uses, are in a package with Python's version in its name, such as `libpython3.12-testsuite`.

`make real` also starts an old Debian in a container, with Podman. Fedora Workstation has it already.

## Get the code and run it

```bash
git clone https://github.com/hackingsage/cloud-from-scratch
cd cloud-from-scratch/alloc
make
make test
```

`make` builds two libraries into `~/cloud-build/alloc`. `make test` tries them out for about half a minute, and every line should end in `ok`.

Now the moment that this part is about. Let's have a program that we didn't write use our memory allocator instead of the system's:

```bash
ALLOC_STATS=1 LD_PRELOAD=~/cloud-build/alloc/liballoc.so python3 -c 'print("hello")'
```

```text
hello
alloc: peak 13344 KiB mapped, 389 KiB in blocks at exit, 12954 KiB held but not in blocks, 0 KiB returned
```

Your numbers will be different. But the second line can only come from *our* code, and it's running inside Python. By the end of this part, you'll know what each word of it means.

> [!WARNING]
> **Common mistake: `export LD_PRELOAD=...`**
>
> Written like above, in front of one command, it counts for that command only. With `export`, *every* program that you start from then on uses our allocator, including `ls` and `git`. It does work, but if you break the allocator in an exercise, you can't even start an editor to fix it. Closing the terminal helps.

## The other commands

| Command | What it does |
|---|---|
| `make tsan` | runs the thread tests again, watched by ThreadSanitizer, which finds data races |
| `make real` | Python, Git, SQLite and an old Debian use our allocator |
| `make plant` | breaks the allocator in eleven ways, and checks that the tests notice; takes a few minutes |

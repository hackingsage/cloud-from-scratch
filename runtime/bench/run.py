"""Our runtime next to Tokio, threads and io_uring:  run.py FOLDER_WITH_PROGRAMS RESULT_FILE [ROUNDS]

The programs are a release build of this folder. The server gets processors 0 to 3, and the client 4 to 7.
"""

import os
import platform
import random
import resource
import statistics
import subprocess
import sys
import time
from pathlib import Path

programs, result = Path(sys.argv[1]).resolve(), Path(sys.argv[2])
rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 5
hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
resource.setrlimit(resource.RLIMIT_NOFILE, (hard, hard))
assert os.cpu_count() >= 8, "this needs 8 processors"

# name: (command, http?, how to recognise it)
servers = {
    "ours": (["ours", "echo", "4"], False, "worker"),
    "tokio": (["tokio", "echo", "4"], False, "tokio-rt-worker"),
    "threads": (["threads"], False, None),
    "ours, 1 thread": (["ours", "echo", "1"], False, "worker"),
    "tokio, 1 thread": (["tokio", "echo", "1"], False, "tokio-rt-worker"),
    "simple, 1 thread": (["ours", "simple", "1"], False, None),
    "io_uring, 1 thread": (["uring"], False, "io_uring"),
    "hyper on ours": (["ours", "hyper", "4"], True, "worker"),
    "hyper on tokio": (["tokio", "hyper", "4"], True, "tokio-rt-worker"),
}
counts = [10, 1000, 10000]


def memory(pid: int) -> int:
    lines = Path(f"/proc/{pid}/status").read_text().splitlines()
    return next(int(line.split()[1]) for line in lines if line.startswith("VmRSS"))


def is_really(pid: int, mark: str | None) -> bool:
    if mark == "io_uring":
        files = [os.readlink(f) for f in Path(f"/proc/{pid}/fd").iterdir()]
        return any("io_uring" in f for f in files)
    names = {(t / "comm").read_text().strip().split(" ")[0] for t in Path(f"/proc/{pid}/task").iterdir()}
    return mark in names if mark else not names & {"worker", "tokio-rt-worker"}


def measure(name: str, count: int) -> tuple[float, float, float, float]:
    command, http, mark = servers[name]
    server = subprocess.Popen(
        ["taskset", "-c", "0-3", programs / command[0], *command[1:]], stdout=subprocess.PIPE, text=True
    )
    try:
        port = server.stdout.readline().strip()
        time.sleep(0.1)
        before = memory(server.pid)
        client = subprocess.Popen(
            ["taskset", "-c", "4-7", programs / "client", port, str(count), "3", *(["http"] if http else [])],
            stdout=subprocess.PIPE,
            text=True,
        )
        # In the middle of the questions: when all connections are there, and a little later
        while len(os.listdir(f"/proc/{server.pid}/fd")) < count:
            assert client.poll() is None, f"{name}: the client gave up"
            time.sleep(0.1)
        time.sleep(2)
        assert is_really(server.pid, mark), f"{name} isn't what it says"
        used = (memory(server.pid) - before) / count
        out = client.communicate(timeout=60)[0]
        assert client.returncode == 0, f"{name}: the client failed"
        speed, median, slowest = map(float, out.split())
        return speed, median, slowest, used
    finally:
        server.kill()
        server.wait()


def costs(name: str, threads: int) -> dict[str, float]:
    out = subprocess.run(["taskset", "-c", "0-3", programs / name, "costs", str(threads)], capture_output=True, text=True, check=True)
    return {line.split()[0]: float(line.split()[1]) for line in out.stdout.splitlines()}


model = next(line.split(":")[1].strip() for line in open("/proc/cpuinfo") if line.startswith("model name"))
lines = [
    f"# {time.strftime('%Y-%m-%d %H:%M')}, {model}, {os.cpu_count()} virtual processors, Linux {platform.release()}, in a VM",
    f"# {rounds} rounds, 3 seconds each; load before: {os.getloadavg()[0]:.2f}",
    "# round server connections questions_per_second median_us slowest_1%_us KiB_per_connection",
]
all_results: dict[tuple, list] = {}
for round in range(1, rounds + 1):
    todo = [(name, count) for name in servers for count in counts]
    random.shuffle(todo)
    for name, count in todo:
        values = measure(name, count)
        all_results.setdefault((name, count), []).append(values)
        lines.append(f"{round} {name.replace(' ', '_')} {count} " + " ".join(f"{v:.1f}" for v in values))
        print(lines[-1], flush=True)
    for name in random.sample(["ours", "tokio"], 2):
        for threads in (1, 4):
            for what, value in costs(name, threads).items():
                all_results.setdefault((what, threads, name), []).append(value)
                lines.append(f"{round} {what} {name}_{threads}_threads {value:.0f} ns")

lines.append("\n# medians: questions per second (lowest to highest), median and slowest 1% in microseconds, KiB per connection")
for count in counts:
    for name in servers:
        rows = all_results[name, count]
        speeds = [r[0] for r in rows]
        middle = [statistics.median(r[i] for r in rows) for i in range(4)]
        lines.append(
            f"{count:6} {name:20} {middle[0]:9.0f} ({min(speeds):.0f} to {max(speeds):.0f})"
            f"  {middle[1]:9.1f} {middle[2]:9.1f} {middle[3]:7.1f}"
        )
lines.append("# nanoseconds, medians (lowest to highest)")
for (what, threads, name), values in sorted((k, v) for k, v in all_results.items() if len(k) == 3):
    lines.append(f"{what:15} {threads} threads  {name:6} {statistics.median(values):6.0f} ({min(values):.0f} to {max(values):.0f})")
result.write_text("\n".join(lines) + "\n")
print("\n".join(lines[-45:]))

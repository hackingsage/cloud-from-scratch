"""Compares our debugger with GDB:  run.py BUILD_FOLDER STRESS_TEST RESULT_FILE [ROUNDS]

BUILD_FOLDER has a release build of `debug` and of the example `steps`.
"""

import os
import platform
import random
import resource
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

build, stress, result = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(sys.argv[3])
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 5
work = Path(tempfile.mkdtemp())
target = work / "target"
subprocess.run(["gcc", "-g", "-O1", "-o", target, Path(__file__).with_name("target.c")], check=True)
hello = work / "hello"
subprocess.run(["gcc", "-g", "-o", hello, Path(__file__).parent.parent / "tests/programs/hello.c"], check=True)


def ours(program: Path, args: list[str], commands: list[str]) -> list:
    return [[build / "release/debug", program, *args], "\n".join(commands) + "\n"]


def gdb(program: Path, args: list[str], commands: list[str]) -> list:
    script = work / "commands"
    script.write_text("set debuginfod enabled off\nset pagination off\nset confirm off\n" + "\n".join(commands) + "\nkill\n")
    return [["gdb", "-q", "-nx", "-batch", "-x", script, "--args", program, *args], ""]


def run(command: list, stdin: str, must: str, times: int) -> tuple[float, float]:
    """Seconds, and the most memory of the debugger in MiB."""
    with open(work / "in", "w") as f:
        f.write(stdin)
    with open(work / "in") as given, open(work / "out", "w") as out:
        start = time.monotonic()
        p = subprocess.Popen(command, stdin=given, stdout=out, stderr=subprocess.STDOUT)
        _, status, usage = os.wait4(p.pid, 0)
        took = time.monotonic() - start
        p.returncode = status
    found = (work / "out").read_text().count(must)
    if found < times:  # a debugger that does nothing is very fast
        sys.exit(f"{command[0]}: only {found} times {must!r}\n" + (work / "out").read_text()[-1500:])
    return took, usage.ru_maxrss / 1024


HITS, WATCHED = 10000, 1000
tests = {
    "one stop": (target, ["1"], ["break hit", "run"], "hit (n=", 1),
    "10,000 stops": (target, [str(HITS)], ["break hit", "run"] + ["continue"] * (HITS - 1), "hit (n=", HITS),
    "watch, 1,000 changes": (target, ["1"], ["break work", "run", "watch watched"] + ["continue"] * WATCHED, "work ()", WATCHED),
    "hello to main": (hello, [], ["break main", "run"], "main () at", 1),
    "mimalloc to main": (stress, ["1", "1", "1"], ["break main", "run"], "main (argc=4", 1),
}
cpu = next(line.split(":")[1].strip() for line in open("/proc/cpuinfo") if line.startswith("model name"))
with result.open("w") as out:
    def say(*what: object) -> None:
        print(*what, flush=True)
        print(*what, file=out, flush=True)

    version = subprocess.run(["gdb", "--version"], capture_output=True, text=True).stdout.splitlines()[0]
    say(f"# {time.strftime('%Y-%m-%d %H:%M')}, {cpu}, {os.cpu_count()} virtual processors, Linux {platform.release()}, in a VM")
    say(f"# {version}; {rounds} rounds; load before: {os.getloadavg()[0]:.2f}")
    say("# round test debugger seconds MiB")
    numbers: dict[tuple, list] = {}
    for number in range(1, rounds + 1):
        for name, (program, args, commands, must, times) in tests.items():
            both = [("ours", ours), ("gdb", gdb)]
            random.shuffle(both)
            for who, make in both:
                # GDB prints "work () at" for a watched change, too
                took, memory = run(*make(program, args, commands), must, times)
                numbers.setdefault((name, who), []).append((took, memory))
                say(number, name.replace(" ", "_"), who, f"{took:.4f}", f"{memory:.0f}")
        for where, prefix in (("anywhere", []), ("on one processor", ["taskset", "-c", "2"])):
            step = float(subprocess.run([*prefix, build / "release/examples/steps", target, "20000"], capture_output=True, text=True, check=True).stdout)
            numbers.setdefault(("step", where), []).append((step, 0))
            say(number, "single_step", where.replace(" ", "_"), f"{step:.0f} ns")

    say("\n# medians (lowest to highest)")
    for name in tests:
        for who in ("ours", "gdb"):
            t = [x for x, _ in numbers[name, who]]
            say(f"{name:22}{who:6}{statistics.median(t) * 1000:10.1f} ms  ({min(t) * 1000:.1f} to {max(t) * 1000:.1f})  {statistics.median(m for _, m in numbers[name, who]):6.0f} MiB")
    for who in ("ours", "gdb"):
        one, many = (statistics.median(x for x, _ in numbers[n, who]) for n in ("one stop", "10,000 stops"))
        say(f"each stop at a breakpoint, {who}: {(many - one) / (HITS - 1) * 1e6:.0f} us")
    for where in ("anywhere", "on one processor"):
        steps = [x for x, _ in numbers["step", where]]
        say(f"one single step, ours, both programs {where}: {statistics.median(steps) / 1000:.1f} us ({min(steps) / 1000:.1f} to {max(steps) / 1000:.1f})")

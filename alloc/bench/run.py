"""Compares our two allocators with three known ones:  run.py BUILD_FOLDER RESULT_FILE [ROUNDS] [SECONDS]

Every round runs all of them, in a different order, so that a slow minute doesn't hit only one.
"""

import os
import platform
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path

build, result = Path(sys.argv[1]).resolve(), Path(sys.argv[2])
rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 5
seconds = sys.argv[4] if len(sys.argv) > 4 else "2"

ALLOCATORS = {
    "glibc": None,
    "jemalloc": "/usr/lib64/libjemalloc.so.2",
    # Fedora's own package doesn't replace malloc, so this one is built from source: see the book, "Proving It"
    "mimalloc": Path.home() / "cloud-build/mimalloc/out/libmimalloc.so",
    "simple": build / "libsimple.so",
    "ours": build / "liballoc.so",
}
SQL = """create table t(id integer primary key, name text, size int);
with recursive n(i) as (select 1 union all select i + 1 from n where i < 500000)
    insert into t select i, 'name ' || (i * 7919 % 500000), i % 1000 from n;
create index by_name on t(name, size);
select count(*), sum(size) from (select * from t order by name);"""


def output(*command: str) -> str:
    return subprocess.run(command, capture_output=True, text=True).stdout.strip()


def run(name: str, *command: str) -> tuple[float, str]:
    library = ALLOCATORS[name]
    if library and not Path(library).exists():
        sys.exit(f"{library} is missing")  # otherwise the loader would only warn, and we'd measure glibc
    env = {**os.environ, "LD_PRELOAD": str(library)} if library else os.environ
    start = time.monotonic()
    done = subprocess.run(command, env=env, capture_output=True, text=True, check=True)
    if done.stderr:
        sys.exit(f"{name}: {done.stderr}")
    return time.monotonic() - start, done.stdout


cpu = next(line.split(":")[1].strip() for line in open("/proc/cpuinfo") if line.startswith("model name"))
with result.open("w") as out:
    def say(*what: object) -> None:
        print(*what, flush=True)
        print(*what, file=out, flush=True)

    say(f"# {time.strftime('%Y-%m-%d %H:%M')}, {cpu}, {os.cpu_count()} virtual processors, Linux {platform.release()}, in a VM")
    say("#", output("rpm", "-q", "glibc", "jemalloc", "sqlite").replace("\n", ", ") + ", mimalloc",
        output("git", "-C", str(Path.home() / "cloud-build/mimalloc"), "describe", "--tags"), "from source")
    say(f"# {rounds} rounds of {seconds} s; load before: {os.getloadavg()[0]:.2f}")
    tests = [(mode, threads) for mode in ("small", "mixed", "large", "remote") for threads in (1, 4, 16)] + [("sqlite", 1)]
    numbers: dict[tuple, list[tuple[float, float]]] = {}
    say("# round test threads allocator result KiB   (result: pairs of malloc and free per second; sqlite: seconds)")
    for number in range(1, rounds + 1):
        for mode, threads in tests:
            order = list(ALLOCATORS)
            random.shuffle(order)
            for name in order:
                if mode == "sqlite":
                    took, _ = run(name, "sqlite3", ":memory:", SQL)
                    value, kib = took, 0.0
                else:
                    _, text = run(name, str(build / "bench"), mode, str(threads), seconds)
                    # ANCHOR: source
                    value, kib, source = text.split()
                    value, kib = float(value), float(kib)
                    if Path(source).resolve() != Path(ALLOCATORS[name] or source).resolve():
                        sys.exit(f"{name}: malloc came from {source}")  # it happened: see above
                    # ANCHOR_END: source
                numbers.setdefault((mode, threads, name), []).append((value, kib))
                say(number, mode, threads, name, f"{value:.3f}" if mode == "sqlite" else f"{value:.0f}", f"{kib:.0f}")

    say("\n# medians (lowest to highest), millions of pairs per second, and MiB at most; sqlite in seconds")
    for mode, threads in tests:
        for name in ALLOCATORS:
            values = [v for v, _ in numbers[mode, threads, name]]
            kib = statistics.median(k for _, k in numbers[mode, threads, name])
            scale = 1 if mode == "sqlite" else 1e6
            say(f"{mode:7}{threads:3}  {name:9}{statistics.median(values) / scale:9.3f}  "
                f"({min(values) / scale:.3f} to {max(values) / scale:.3f})" + (f"{kib / 1024:9.0f} MiB" if kib else ""))

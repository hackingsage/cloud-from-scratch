"""Our store next to SQLite, redb and the simple one, and our server next to Valkey:
run.py STORE_BENCH STORED FOLDER_FOR_DATA RESULT_FILE [ROUNDS]

All of them wait for the disk at each commit: SQLite with its log and synchronous=FULL, Valkey with appendfsync=always.
"""

import csv
import io
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

bench, stored, data, result = (Path(a).resolve() for a in sys.argv[1:5])
rounds = int(sys.argv[5]) if len(sys.argv) > 5 else 5


def fresh() -> Path:
    shutil.rmtree(data, ignore_errors=True)
    data.mkdir(parents=True)
    # btrfs never writes over old data. With random pages, that makes every database many times slower, so it recommends
    # to switch that off for them. On other file systems, this does nothing.
    subprocess.run(["chattr", "+C", data], stderr=subprocess.DEVNULL)
    subprocess.run(["sync"], check=True)
    time.sleep(1)
    return data


# Some virtual disks now and then lose the message that something is done, and Linux only looks for itself after 30 seconds.
# That has nothing to do with the store. store-bench leaves out single waits of more than a second. Here, whatever had one is
# repeated.
left_out, repeated = 0.0, 0


def program(engine: str, work: str) -> list[tuple[str, float]]:
    global left_out
    out = subprocess.run([bench, engine, work, data], capture_output=True, text=True, timeout=900)
    assert out.returncode == 0 or work == "fill" and engine != "simple", out.stderr
    left_out += sum(float(line.split()[2]) for line in out.stderr.splitlines() if line.startswith("left out"))
    return [(line.rsplit(": ", 1)[0], float(line.rsplit(": ", 1)[1])) for line in out.stdout.splitlines()]


def server(name: str) -> list[tuple[str, float]]:
    global repeated
    port = "7333"
    command = {
        "ours": [stored, "--port", port, data / "s"],
        "valkey": ["valkey-server", "--port", port, "--save", "", "--appendonly", "yes", "--appendfsync", "always", "--dir", data],
    }[name]
    process = subprocess.Popen(command, stdout=subprocess.DEVNULL)
    try:
        time.sleep(1)
        ask = ["valkey-benchmark", "-p", port, "-d", "100", "-r", "100000", "--csv", "-t"]
        subprocess.run([*ask, "set", "-n", "100000", "-c", "50", "-P", "16"], check=True, capture_output=True)
        values = []
        for clients, pipeline, sets, gets in [(1, 1, 3000, 50000), (50, 1, 30000, 200000), (50, 16, 100000, 1000000)]:
            for what, count in [("set", sets), ("get", gets)]:
                while True:
                    command = [*ask, what, "-n", str(count), "-c", str(clients), "-P", str(pipeline)]
                    text = subprocess.run(command, check=True, capture_output=True, text=True).stdout
                    row = list(csv.DictReader(io.StringIO(text)))[0]
                    if float(row["max_latency_ms"]) < 1000:
                        break
                    repeated += 1
                values.append((f"server {what.upper()}, {clients} clients, {pipeline} at once", float(row["rps"])))
        return values
    finally:
        process.kill()
        process.wait()


model = next(line.split(":")[1].strip() for line in open("/proc/cpuinfo") if line.startswith("model name"))
lines = [
    f"# {time.strftime('%Y-%m-%d %H:%M')}, {model}, {os.cpu_count()} virtual processors, Linux {platform.release()}, in a VM",
    f"# {rounds} rounds; load before: {os.getloadavg()[0]:.2f}. 200,000 keys of 16 bytes with values of 100",
    "# per second, if it doesn't say something else",
]
todo = [(e, w) for e in ("ours", "sqlite", "redb") for w in ("save", "order", "random", "crash")]
todo += [("simple", "save"), ("simple", "crash"), ("ours", "server"), ("valkey", "server")]
all_values: dict[tuple[str, str], list[float]] = {}
for round in range(1, rounds + 1):
    random.shuffle(todo)
    for engine, work in todo:
        while True:
            fresh()
            if work == "server":
                values = server(engine)
            elif work == "crash":
                program(engine, "fill")
                values = program(engine, "open")
            else:
                values = program(engine, work)
            if work != "crash" or values[0][1] < 1000:
                break
            repeated += 1
        for what, value in values:
            all_values.setdefault((what, engine), []).append(value)
            lines.append(f"{round} {engine}, {what}: {value:.2f}")
            print(lines[-1], flush=True)
shutil.rmtree(data)

lines.append(f"\n# The virtual disk loses interrupts: {left_out:.0f} s of waiting were left out, and {repeated} measurements repeated")
lines.append("# medians (lowest to highest)")
for what in dict.fromkeys(w for w, _ in all_values):
    for engine in ("ours", "sqlite", "redb", "simple", "valkey"):
        if (what, engine) in all_values:
            v = all_values[what, engine]
            lines.append(f"{what:42} {engine:7} {statistics.median(v):12.1f} ({min(v):.1f} to {max(v):.1f})")
result.write_text("\n".join(lines) + "\n")
print("\n".join(lines[lines.index("# medians (lowest to highest)") :]))

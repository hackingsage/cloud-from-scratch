"""Our TCP next to smoltcp and Linux:  run.py FOLDER_WITH_PROGRAMS NET_SHELL RESULT_FILE [ROUNDS]

The programs are a release build of this folder. Each measurement has a private network of its own. Ours and smoltcp are
behind the same kind of virtual card. Linux can't stand behind that, so its TCP is measured over a pair of virtual cables,
once with its shortcuts for large packets (offloads), and once without. The client is always Linux.
"""

import os
import platform
import random
import statistics
import subprocess
import sys
import time
from pathlib import Path

programs, shell, result = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve(), Path(sys.argv[3])
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 5

servers = ["ours", "smoltcp", "simple", "linux", "linux, offloads"]
# loss in each direction in percent, delay there and back in milliseconds
networks = [(0, 0), (1, 0), (5, 0), (0, 20), (1, 20), (5, 20)]


def netem(card: str, loss: float, delay: float) -> str:
    return f"tc qdisc add dev {card} root netem limit 100000 loss {loss}% delay {delay / 2}ms" if loss or delay else "true"


def script(server: str, loss: float, delay: float, question: str) -> str:
    client = f"taskset -c 4-7 {programs}/client {question}"
    if server.startswith("linux"):
        off = "" if "offloads" in server else "ethtool -K $C tso off gso off gro off tx off >/dev/null 2>&1;"
        return f"""
            ip link set lo up; ip link add v0 type veth peer name v1
            unshare -n sleep 1000 & P=$!; sleep 0.2
            ip link set v1 netns $P
            ip addr add 10.7.0.1/24 dev v0; ip link set v0 up; C=v0; {off} {netem("v0", loss, delay)}
            nsenter -t $P -n sh -c 'ip addr add 10.7.0.2/24 dev v1; ip link set v1 up; C=v1; {off} {netem("v1", loss, delay)}'
            nsenter -t $P -n taskset -c 0-3 {programs}/linux & S=$!; sleep 0.3
            {client}; code=$?; kill $S $P; exit $code"""
    program = "ours simple" if server == "simple" else server
    both = (
        f"""ip link add ifb0 type ifb; ip link set ifb0 up; tc qdisc add dev cloud0 handle ffff: ingress
            tc filter add dev cloud0 parent ffff: protocol all u32 match u32 0 0 action mirred egress redirect dev ifb0
            {netem("ifb0", loss, delay)}; {netem("cloud0", loss, delay)}"""
        if loss or delay
        else "true"
    )
    return f"""
            ip neigh replace 10.7.0.2 lladdr 02:00:00:00:00:02 dev cloud0 nud permanent
            {both}
            taskset -c 0-3 {programs}/{program} & S=$!; sleep 0.3
            {client}; code=$?; kill $S; exit $code"""


def measure(server: str, loss: float, delay: float, question: str) -> list[float]:
    command = ["unshare", "-Urn", "sh"] if server.startswith("linux") else [shell, "sh"]
    out = subprocess.run([*command, "-c", script(server, loss, delay, question)], capture_output=True, text=True, timeout=120)
    assert out.returncode == 0, f"{server} {loss} {delay} {question}: {out.stderr}"
    return [float(n) for n in out.stdout.split()]


model = next(line.split(":")[1].strip() for line in open("/proc/cpuinfo") if line.startswith("model name"))
lines = [
    f"# {time.strftime('%Y-%m-%d %H:%M')}, {model}, {os.cpu_count()} virtual processors, Linux {platform.release()}, in a VM",
    f"# {rounds} rounds; load before: {os.getloadavg()[0]:.2f}. Loss is in each direction, delay is there and back",
    "# round what server loss_% delay_ms: MiB per second, or median and slowest 1% in microseconds",
]
all_results: dict[tuple, list] = {}
for round in range(1, rounds + 1):
    todo = [("download", s, *n) for s in servers for n in networks]
    todo += [(what, s, 0, 0) for s in servers if s != "simple" for what in ("question", "connect")]
    random.shuffle(todo)
    for what, server, loss, delay in todo:
        # The simple one sends one segment for each round trip, so it gets a smaller answer to send.
        question = f"download 5 {2_000_000 if server == 'simple' else 100_000_000_000}" if what == "download" else f"{what} 2"
        values = measure(server, loss, delay, question)
        all_results.setdefault((what, server, loss, delay), []).append(values)
        lines.append(f"{round} {what} {server.replace(' ', '_')} {loss} {delay}: " + " ".join(f"{v:.3f}" for v in values))
        print(lines[-1], flush=True)

lines.append("\n# medians (lowest to highest). Downloads in MiB per second")
for loss, delay in networks:
    for server in servers:
        speeds = [v[0] for v in all_results["download", server, loss, delay]]
        middle = statistics.median(speeds)
        lines.append(f"{loss:2}% loss, {delay:2} ms  {server:16} {middle:9.2f} ({min(speeds):.2f} to {max(speeds):.2f})")
lines.append("# microseconds: median, and slowest 1%")
for what in ("question", "connect"):
    for server in servers:
        if (what, server, 0, 0) in all_results:
            rows = all_results[what, server, 0, 0]
            half, slow = (statistics.median(r[i] for r in rows) for i in (0, 1))
            lines.append(f"{what:9} {server:16} {half:8.1f} {slow:8.1f} (median from {min(r[0] for r in rows):.1f} to {max(r[0] for r in rows):.1f})")
result.write_text("\n".join(lines) + "\n")
print("\n".join(lines[-42:]))

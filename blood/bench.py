#!/usr/bin/env python3
"""Compare the Rust and Blood builds of modelcmp: python3 bench.py RUST BLOOD [--runs N] [--refresh N]

Works on a copy of the cache (~/.cache/modelcmp, or under XDG_CACHE_HOME) with an empty config, so
your own files are not touched. The two binaries take turns. It stops at a run that fails, prints
other bytes than the other binary's, or refreshes the cache, which would time a download.
"""
import argparse, fcntl, json, os, pty, re, resource, select, shutil, signal, struct, subprocess, sys, tempfile, termios, time
from statistics import median

p = argparse.ArgumentParser()
p.add_argument("rust")
p.add_argument("blood")
p.add_argument("--runs", type=int, default=20)
p.add_argument("--refresh", type=int, default=0, help="time N full downloads per side instead")
args = p.parse_args()
SIDES = {"rust": os.path.abspath(args.rust), "blood": os.path.abspath(args.blood)}

tmp = tempfile.mkdtemp(prefix="modelcmp-bench-")
cache, config = f"{tmp}/cache/modelcmp", f"{tmp}/config/modelcmp"
shutil.copytree(os.path.join(os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "modelcmp"), cache)
os.makedirs(config)
# Skips the intro and the harness question, which a first launch shows.
json.dump({"seen": "0.8.0", "harness_asked": True}, open(f"{config}/user.json", "w"))
env = {**os.environ, "XDG_CACHE_HOME": f"{tmp}/cache", "XDG_CONFIG_HOME": f"{tmp}/config", "TERM": "xterm-256color"}
# The TUI asks the terminal for its colours when these are set, and this pty does not answer.
for k in ("COLORTERM", "WSL_DISTRO_NAME"):
    env.pop(k, None)


def same(out):
    """`out` with long decimals cut to 12 digits: serde_json reads some one unit off in the last place."""
    return re.sub(rb"\d+\.\d{12,}", lambda m: b"%.12g" % float(m[0]), out)


def spent():
    """CPU time of the children waited for, in ms."""
    r = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (r.ru_utime + r.ru_stime) * 1000


def order(i):
    return list(SIDES)[:: 1 if i % 2 else -1]


def row(name, unit, got):
    r, b = (median(got[s]) for s in SIDES)
    cells = [f"{median(v):8.1f} [{min(v):.1f}-{max(v):.1f}]" for v in got.values()]
    print(f"{name:24} {unit:4} {cells[0]:26} {cells[1]:26} {b / r if r else float('nan'):5.2f}x  n={len(got['rust'])}", flush=True)


def cli(name, argv, runs):
    ms, cpu, mem = ({s: [] for s in SIDES} for _ in range(3))
    out = {}
    for i in range(runs + 1):
        for s in order(i):
            t, c = time.perf_counter(), spent()
            r = subprocess.run([SIDES[s], *argv], env=env, capture_output=True)
            t, c = (time.perf_counter() - t) * 1000, spent() - c
            if r.returncode or not r.stdout:
                sys.exit(f"{s} {argv}: exit {r.returncode}, {len(r.stdout)} bytes, {r.stderr.decode()[-300:]}")
            if "--refresh" in argv:
                if any(w in r.stderr for w in (b"could not", b"refresh failed", b"sent no")):
                    sys.exit(f"{s}: a download failed, {r.stderr.decode()[-300:]}")
            else:
                if b"downloading" in r.stderr or b"in the background" in r.stderr:
                    sys.exit(f"{s} {argv}: the cache is stale, run `modelcmp list --refresh` with this build first")
                if same(out.setdefault("first", r.stdout)) != same(r.stdout):
                    open("bench-want", "wb").write(out["first"])
                    open("bench-got", "wb").write(r.stdout)
                    sys.exit(f"{s} {argv}: other output than the first run's, see bench-want and bench-got")
            if i:  # The first run of each warms the page cache.
                ms[s].append(t)
                cpu[s].append(c)
    # Apart from the timing, through a small parent: a child's peak starts at its parent's.
    for i in range(min(runs, 5)):
        for s in order(i):
            r = subprocess.run(["/usr/bin/time", "-f", "%M", SIDES[s], *argv], env=env, capture_output=True, text=True)
            mem[s].append(int(r.stderr.split()[-1]) / 1024)
    row(name, "ms", ms)
    row("  cpu", "ms", cpu)
    row("  peak memory", "MB", mem)
    if out:
        print(f"  output {len(out['first'])} bytes, the same in every run")


def drain(fd, quiet):
    """The bytes until `quiet` seconds pass without any, and when the last ones came."""
    got, last = b"", None
    while select.select([fd], [], [], quiet)[0]:
        try:
            got += os.read(fd, 1 << 16)
        except OSError:
            break
        last = time.perf_counter()
    return got, last


def ticks(pid):
    f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(f[11]) + int(f[12])) * 1000 / os.sysconf("SC_CLK_TCK")


def tui(runs, keys):
    start, first, cpu, rss = ({s: [] for s in SIDES} for _ in range(4))
    for i in range(runs):
        for s in order(i):
            t = time.perf_counter()
            pid, fd = pty.fork()
            if not pid:
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 45, 160, 0, 0))
                os.execve(SIDES[s], [SIDES[s]], env)
            got = b""
            while b"Price" not in got:
                if not select.select([fd], [], [], 5)[0]:
                    sys.exit(f"{s}: no table after 5 s, {got[-300:]!r}")
                got += os.read(fd, 1 << 16)
            start[s].append((time.perf_counter() - t) * 1000)
            drain(fd, 0.5)
            before = ticks(pid)
            for _ in range(keys):
                t = time.perf_counter()
                os.write(fd, b"j")
                if not select.select([fd], [], [], 1)[0]:
                    sys.exit(f"{s}: a key drew nothing")
                first[s].append((time.perf_counter() - t) * 1000)
                drain(fd, 0.01)
            cpu[s].append((ticks(pid) - before) / keys)
            status = open(f"/proc/{pid}/status").read()
            rss[s].append(int(status.split("VmRSS:")[1].split()[0]) / 1024)
            os.kill(pid, signal.SIGTERM)
            drain(fd, 0.2)
            os.close(fd)
            os.waitpid(pid, 0)
    row("tui start to table", "ms", start)
    row("tui key to first output", "ms", first)
    row("  cpu per key", "ms", cpu)
    row("  memory (RSS)", "MB", rss)


try:
    print(f"{'':29} {'rust':26} {'blood':26} blood/rust, medians [min-max]")
    if args.refresh:
        cli("list --all --refresh", ["list", "--all", "--refresh"], args.refresh)
    else:
        cli("--version", ["--version"], args.runs)
        cli("list --all", ["list", "--all"], args.runs)
        cli("list --all --json", ["list", "--all", "--json"], args.runs)
        cli("pick", ["pick"], args.runs)
        cli("recommend", ["recommend"], args.runs)
        tui(max(args.runs // 4, 5), 60)
finally:
    shutil.rmtree(tmp)

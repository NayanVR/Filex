#!/usr/bin/env python3
"""Linux release-qualification runs for the index daemon (FIL-7).

The Linux counterpart of `scripts/profile.py`, which is macOS-only (libproc,
System Events). It measures `filex-indexd` alone, with no UI: the daemon and
its segment workers run in their own cgroup-v1 groups (memory, cpuacct,
blkio), so a worker's peak memory and CPU are counted after it
exits. The daemon is driven over its real loopback IPC, the same frames the
app sends. Needs root (cgroups, drop_caches).

  qualify_linux.py startup  --root TREE --data DIR [--idle 600] [--cold]
  qualify_linux.py churn    --root TREE --data DIR --minutes 65
  qualify_linux.py cold     --root TREE --data DIR
  qualify_linux.py scenario --root TREE --data DIR
  qualify_linux.py capped   --limit-mb N [--label L] -- COMMAND ...

`startup` indexes TREE from an empty DIR and then samples it idle. The others
reuse DIR's index. Output: CSV samples and a JSON summary under --out
(default target/qualify/). Queries are the 37 fixtures in
tests/fixtures/index-v2/workload.json, so reports hold aggregates only.
"""
import argparse
import csv
import glob
import json
import os
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DAEMON = os.path.join(REPO, "target", "release", "filex-indexd")
CG = "/sys/fs/cgroup"
CONTROLLERS = ("memory", "cpuacct", "blkio")
PAGE = os.sysconf("SC_PAGE_SIZE")
TICK = os.sysconf("SC_CLK_TCK")
MB = 1024 * 1024


def fixtures():
    with open(os.path.join(REPO, "tests/fixtures/index-v2/workload.json")) as f:
        return json.load(f)["queries"]


# ---- IPC -------------------------------------------------------------------

class Client:
    """Length-prefixed JSON frames, as `daemon::ipc::{write,read}_frame`."""

    def __init__(self, data):
        with open(os.path.join(data, "endpoint.json")) as f:
            ep = json.load(f)
        self.port, self.token, self.version = ep["port"], ep["token"], ep["version"]
        self.request = 0

    def call(self, command, timeout=30):
        body = json.dumps({"version": self.version, "token": self.token, "command": command}).encode()
        with socket.create_connection(("127.0.0.1", self.port), timeout=timeout) as s:
            s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            s.sendall(struct.pack("<I", len(body)) + body)
            n = struct.unpack("<I", recv_exact(s, 4))[0]
            reply = json.loads(recv_exact(s, n))
        if isinstance(reply, dict) and "Error" in reply:
            raise RuntimeError(reply["Error"])
        return reply

    def status(self):
        return self.call("Status")["Status"]

    def search(self, text, limit=100):
        self.request += 1
        q = {"text": text, "filters": [], "scope": None, "allowed": None, "limit": limit,
             "offset": 0, "fuzzy": True, "client": 1, "request": self.request, "epoch_hint": None}
        t = time.perf_counter()
        page = self.call({"Search": q})["Page"]
        return (time.perf_counter() - t) * 1000, page


def recv_exact(s, n):
    buf = bytearray()
    while len(buf) < n:
        chunk = s.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("daemon closed the connection")
        buf += chunk
    return bytes(buf)


# ---- process + cgroup sampling --------------------------------------------

def cg_path(ctrl, name):
    return os.path.join(CG, ctrl, name)


def cg_create(name, memory_limit=None):
    for c in CONTROLLERS:
        os.makedirs(cg_path(c, name), exist_ok=True)
    if memory_limit:
        write(cg_path("memory", name) + "/memory.limit_in_bytes", str(memory_limit))
    write(cg_path("memory", name) + "/memory.max_usage_in_bytes", "0")


def cg_remove(name):
    for c in CONTROLLERS:
        try:
            os.rmdir(cg_path(c, name))
        except OSError:
            pass


def write(path, value):
    with open(path, "w") as f:
        f.write(value)


def read(path):
    with open(path) as f:
        return f.read()


def kv(text):
    return {k: int(v) for k, v in (l.split()[:2] for l in text.splitlines() if l.strip())}


def device_io():
    """Device-wide bytes read/written since boot. This VM's virtio disk is not
    accounted per cgroup (blkio stays at 0), so I/O is measured for the whole
    device: valid only while nothing else on the machine does disk I/O."""
    io = {"Read": 0, "Write": 0}
    for dev in os.listdir("/sys/block"):
        if dev.startswith(("loop", "ram", "zram")):
            continue
        f = read(f"/sys/block/{dev}/stat").split()
        io["Read"] += int(f[2]) * 512
        io["Write"] += int(f[6]) * 512
    return io


def cg_sample(name):
    m = cg_path("memory", name)
    stat = kv(read(m + "/memory.stat"))
    io = device_io()
    return {
        "cg_rss": stat.get("rss", 0) + stat.get("mapped_file", 0),
        "cg_anon": stat.get("rss", 0),
        "cg_cache": stat.get("cache", 0),
        "cg_peak": int(read(m + "/memory.max_usage_in_bytes")),
        "cg_failcnt": int(read(m + "/memory.failcnt")),
        "cg_cpu_s": int(read(cg_path("cpuacct", name) + "/cpuacct.usage")) / 1e9,
        "cg_read": io["Read"],
        "cg_write": io["Write"],
        "cg_procs": len(read(m + "/cgroup.procs").split()),
    }


def proc_sample(pid):
    try:
        st = read(f"/proc/{pid}/status")
        stat = read(f"/proc/{pid}/stat").rsplit(")", 1)[1].split()
        io = kv(read(f"/proc/{pid}/io").replace(":", ""))
    except (FileNotFoundError, ProcessLookupError):
        return None
    f = {l.split(":")[0]: l.split(":")[1].split() for l in st.splitlines() if ":" in l}
    kb = lambda k: int(f.get(k, ["0"])[0]) * 1024
    return {
        "rss": kb("VmRSS"), "rss_anon": kb("RssAnon"), "rss_file": kb("RssFile"),
        "hwm": kb("VmHWM"), "threads": int(f.get("Threads", ["0"])[0]),
        "cpu_s": (int(stat[11]) + int(stat[12])) / TICK,
        "read": io.get("read_bytes", 0), "write": io.get("write_bytes", 0),
    }


class Daemon:
    def __init__(self, args, name, memory_limit=None):
        self.args, self.name = args, name
        cg_remove(name)
        cg_create(name, memory_limit)
        self.xdg = os.path.join(args.data, "xdg")
        os.makedirs(self.xdg, exist_ok=True)
        env = dict(os.environ, XDG_DATA_HOME=self.xdg, XDG_CONFIG_HOME=os.path.join(self.xdg, "config"), RUST_LOG=os.environ.get("RUST_LOG", "filex=info"))
        joins = "; ".join(f"echo $$ > {cg_path(c, name)}/cgroup.procs" for c in CONTROLLERS)
        cmd = f'{joins}; exec "$0" --data-dir "$1" "$2"'
        self.started = time.time()
        self.proc = subprocess.Popen(["sh", "-c", cmd, DAEMON, os.path.join(args.data, "index"), args.root],
                                     env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        self.client = None

    def connect(self, wait=60):
        end = time.time() + wait
        while time.time() < end:
            try:
                self.client = Client(os.path.join(self.args.data, "index"))
                self.client.status()
                return self.client
            except (OSError, ValueError, KeyError, RuntimeError):
                time.sleep(0.05)
        raise RuntimeError("daemon did not come up")

    def sample(self):
        s = {"t": round(time.time() - self.started, 2)}
        p = proc_sample(self.proc.pid)
        if p:
            s.update(p)
        s.update(cg_sample(self.name))
        return s

    def stop(self):
        t = time.time()
        self.proc.terminate()
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        took = time.time() - t
        for _ in range(50):
            if not read(cg_path("memory", self.name) + "/cgroup.procs").split():
                break
            time.sleep(0.1)
        final = cg_sample(self.name)
        cg_remove(self.name)
        return took, final

    def log_lines(self):
        """This daemon's log lines only: earlier runs share the log directory."""
        since = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(int(self.started)))
        out = []
        for path in sorted(glob.glob(os.path.join(self.xdg, "filex", "logs", "filex-indexd*"))):
            with open(path, errors="replace") as f:
                out += [l for l in f.read().splitlines() if l[:19] >= since]
        return out


class Sampler(threading.Thread):
    """Samples the daemon every `period` seconds into rows, tagged with the
    current phase and the daemon's own building/progress state."""

    def __init__(self, daemon, period=0.5):
        super().__init__(daemon=True)
        self.d, self.period, self.rows, self.phase = daemon, period, [], "start"
        self.halt = threading.Event()

    def run(self):
        while not self.halt.is_set():
            s = self.d.sample()
            s["phase"] = self.phase
            try:
                st = self.d.client.status() if self.d.client else None
            except Exception:
                st = None
            if st:
                s["epoch"], s["building"] = st["epoch"], int(st["building"])
                s["scanned"] = (st.get("progress") or {}).get("scanned", "")
                s["files"] = sum(r["files"] for r in st["roots"])
            self.rows.append(s)
            self.halt.wait(self.period)

    def stop(self):
        self.halt.set()
        self.join()


def ready(st):
    return st["epoch"] > 0 and not st["building"] and not st.get("progress")


def wait_ready(client, timeout=3600):
    while True:
        st = client.status()
        if ready(st):
            return st
        if timeout <= 0:
            raise RuntimeError("index not ready")
        time.sleep(0.1)
        timeout -= 0.1


def drop_caches():
    os.sync()
    write("/proc/sys/vm/drop_caches", "3")


def out_dir(args):
    d = os.path.join(args.out, args.cmd)
    os.makedirs(d, exist_ok=True)
    return d


def save(args, rows, summary):
    d = out_dir(args)
    if rows:
        keys = sorted({k for r in rows for k in r}, key=lambda k: (k != "t", k != "phase", k))
        with open(os.path.join(d, "samples.csv"), "w", newline="") as f:
            w = csv.DictWriter(f, keys)
            w.writeheader()
            w.writerows(rows)
    with open(os.path.join(d, "summary.json"), "w") as f:
        json.dump(summary, f, indent=2)
    print(json.dumps(summary, indent=2))


def pct(values, p):
    if not values:
        return None
    v = sorted(values)
    return round(v[min(len(v) - 1, int(len(v) * p / 100))], 2)


def phase_stats(rows, phase):
    r = [x for x in rows if x["phase"] == phase and "rss" in x]
    if len(r) < 2:
        return None
    a, b = r[0], r[-1]
    secs = b["t"] - a["t"]
    return {
        "seconds": round(secs, 1),
        "daemon_cpu_avg_pct": round(100 * (b["cpu_s"] - a["cpu_s"]) / secs, 1),
        "group_cpu_avg_pct": round(100 * (b["cg_cpu_s"] - a["cg_cpu_s"]) / secs, 1),
        "daemon_rss_avg_mb": round(sum(x["rss"] for x in r) / len(r) / MB, 1),
        "daemon_rss_peak_mb": round(max(x["rss"] for x in r) / MB, 1),
        "daemon_anon_avg_mb": round(sum(x["rss_anon"] for x in r) / len(r) / MB, 1),
        "group_rss_peak_mb": round(max(x["cg_rss"] for x in r) / MB, 1),
        "disk_read_mb": round((b["cg_read"] - a["cg_read"]) / MB, 1),
        "disk_write_mb": round((b["cg_write"] - a["cg_write"]) / MB, 1),
        "builds_seen": len({x.get("epoch") for x in r}) - 1,
    }


PUBLISHED = re.compile(r"mode=(\w+) delta=(\w+) secs=([\d.]+) records=(\d+) bytes=(\d+)")


def published(lines):
    out = []
    for l in lines:
        m = PUBLISHED.search(l)
        if m and "index generation published" in l:
            out.append({"at": l[:27], "mode": m[1], "delta": m[2] == "true", "secs": float(m[3]),
                        "records": int(m[4]), "bytes": int(m[5])})
    return out


# ---- commands --------------------------------------------------------------

def cmd_startup(args):
    shutil.rmtree(os.path.join(args.data, "index"), ignore_errors=True)
    shutil.rmtree(os.path.join(args.data, "xdg"), ignore_errors=True)
    if args.cold:
        drop_caches()
    d = Daemon(args, "fxq-startup", args.limit_mb * MB if args.limit_mb else None)
    c = d.connect()
    s = Sampler(d)
    s.phase = "index"
    s.start()
    first_status = time.time() - d.started
    try:
        st = wait_ready(c, timeout=args.ready_timeout)
        indexed = time.time() - d.started
    except RuntimeError:
        # Never became ready (e.g. the segment worker keeps being OOM-killed):
        # record what the daemon reports instead of an index time.
        s.stop()
        st = c.status()
        alive = d.proc.poll() is None
        stop_secs, final = d.stop()
        summary = {"limit_mb": args.limit_mb, "ready": False, "after_seconds": args.ready_timeout,
                   "daemon_alive": alive, "status": st, "builds": published(d.log_lines()),
                   "worker_failures": sum("worker" in l and ("fail" in l or "SIGKILL" in l) for l in d.log_lines()),
                   "log_tail": [l[:240] for l in d.log_lines() if " WARN " in l or " ERROR " in l][-6:],
                   "group_peak_mb": round(final["cg_peak"] / MB, 1), "failcnt": final["cg_failcnt"],
                   "index_phase": phase_stats(s.rows, "index")}
        return save(args, s.rows, summary)
    indexed = time.time() - d.started
    s.phase = "idle"
    idle_from = time.time()
    time.sleep(args.idle)
    s.stop()
    stop_secs, final = d.stop()
    idx = [r for r in s.rows if r["phase"] == "index" and "rss" in r]
    idle = [r for r in s.rows if r["phase"] == "idle" and "rss" in r]
    tail = [r for r in idle if r["t"] >= idle[-1]["t"] - 60]
    summary = {
        "limit_mb": args.limit_mb,
        "ready": True,
        "entries": sum(r["files"] for r in st["roots"]),
        "skipped": st.get("skipped"),
        "cold_page_cache": args.cold,
        "endpoint_seconds": round(first_status, 2),
        "indexed_seconds": round(indexed, 1),
        "index_phase": phase_stats(s.rows, "index"),
        "index_daemon_rss_peak_mb": round(max(r["rss"] for r in idx) / MB, 1),
        "index_group_peak_mb": round(final["cg_peak"] / MB, 1),
        "idle_seconds": round(time.time() - idle_from, 0),
        "idle_phase": phase_stats(s.rows, "idle"),
        "idle_last_minute": {
            "daemon_rss_mb": round(sum(r["rss"] for r in tail) / len(tail) / MB, 1),
            "daemon_anon_mb": round(sum(r["rss_anon"] for r in tail) / len(tail) / MB, 1),
            "daemon_file_mb": round(sum(r["rss_file"] for r in tail) / len(tail) / MB, 1),
            "threads": tail[-1]["threads"],
        },
        "builds": published(d.log_lines()),
        "index_bytes": dir_bytes(os.path.join(args.data, "index")),
        "sigterm_exit_seconds": round(stop_secs, 2),
    }
    save(args, s.rows, summary)


def dir_bytes(path):
    total = 0
    for dp, _, fs in os.walk(path):
        for f in fs:
            try:
                total += os.path.getsize(os.path.join(dp, f))
            except OSError:
                pass
    return total


class Churn:
    """A machine that never goes quiet: a cache-like trickle every couple of
    seconds, plus periodic package-install bursts and their removal."""

    def __init__(self, root, seed=11):
        self.base = os.path.join(root, ".churn")
        self.rng = random.Random(seed)
        self.trickle = os.path.join(self.base, "trickle")
        os.makedirs(self.trickle, exist_ok=True)
        self.live, self.n, self.ops = [], 0, 0

    def tick(self):
        self.n += 1
        p = os.path.join(self.trickle, f"blob-{self.n:07d}")
        with open(p, "w") as f:
            f.write("x" * self.rng.randrange(1, 4096))
        self.live.append(p)
        if len(self.live) > 200:
            os.unlink(self.live.pop(0))
        self.ops += 1

    def burst(self, tag, files):
        top = os.path.join(self.base, f"install-{tag}")
        for k in range(files):
            d = os.path.join(top, f"pkg-{k // 20:04d}")
            if k % 20 == 0:
                os.makedirs(d, exist_ok=True)
            open(os.path.join(d, f"file-{k:05d}.js"), "w").close()
        self.ops += files
        return top

    def remove(self, top):
        n = sum(len(fs) + len(ds) for _, ds, fs in os.walk(top))
        shutil.rmtree(top)
        self.ops += n


def query_loop(client, halt, sampler, results, period=1.0):
    qs = fixtures()
    i = 0
    while not halt.is_set():
        q = qs[i % len(qs)]
        i += 1
        building = bool(sampler.rows and sampler.rows[-1].get("building"))
        try:
            ms, page = client.search(q)
            results.append({"t": time.time(), "q": i % len(qs), "ms": ms, "building": building,
                            "hits": len(page["hits"]), "partial": page["partial"]})
        except Exception as e:
            results.append({"t": time.time(), "q": i % len(qs), "error": str(e)[:80], "building": building})
        halt.wait(period)


def latency(results, building=None):
    ms = [r["ms"] for r in results if "ms" in r and (building is None or r["building"] == building)]
    return {"n": len(ms), "p50_ms": pct(ms, 50), "p95_ms": pct(ms, 95), "p99_ms": pct(ms, 99),
            "max_ms": round(max(ms), 2) if ms else None,
            "errors": sum(1 for r in results if "error" in r and (building is None or r["building"] == building))}


def cmd_churn(args):
    d = Daemon(args, "fxq-churn")
    c = d.connect()
    wait_ready(c)
    s = Sampler(d, period=1.0)
    s.phase = "churn"
    s.start()
    results, halt = [], threading.Event()
    q = threading.Thread(target=query_loop, args=(Daemon.connect(d), halt, s, results), daemon=True)
    q.start()
    churn = Churn(args.root)
    start, last_burst, last_big, installs, bursts = time.time(), time.time(), time.time(), [], 0
    end = start + args.minutes * 60
    try:
        while time.time() < end:
            churn.tick()
            now = time.time()
            if now - last_burst >= 600:
                last_burst = now
                bursts += 1
                installs.append(churn.burst(f"{bursts:03d}", 5000))
                if len(installs) > 2:
                    churn.remove(installs.pop(0))
            if now - last_big >= 1800:
                last_big = now
                churn.remove(churn.burst(f"big-{int(now)}", 30000))
            time.sleep(2)
        for top in installs:
            churn.remove(top)
        s.phase = "settle"
        time.sleep(args.settle)
    except BaseException:
        d.stop()
        raise
    finally:
        halt.set()
        q.join()
        s.stop()
    stop_secs, final = d.stop()
    builds = published(d.log_lines())
    summary = {
        "minutes": args.minutes,
        "filesystem_ops": churn.ops,
        "churn_phase": phase_stats(s.rows, "churn"),
        "settle_phase": phase_stats(s.rows, "settle"),
        "group_memory_peak_mb": round(final["cg_peak"] / MB, 1),
        "builds": builds,
        "build_count": len(builds),
        "build_secs_p50": pct([b["secs"] for b in builds], 50),
        "build_secs_max": max([b["secs"] for b in builds], default=None),
        "search_all": latency(results),
        "search_while_building": latency(results, True),
        "search_while_idle": latency(results, False),
        "sigterm_exit_seconds": round(stop_secs, 2),
    }
    shutil.rmtree(churn.base, ignore_errors=True)
    save(args, s.rows, summary)


def cmd_cold(args):
    qs = fixtures()
    # Cold process and cold page cache: the closest Linux analogue of a reboot.
    drop_caches()
    d = Daemon(args, "fxq-cold")
    c = d.connect()
    endpoint = time.time() - d.started
    st = c.status()
    first_ms, _ = c.search(qs[14])  # "report"
    wait_ready(c)
    ready_s = time.time() - d.started
    rows = []
    for i, q in enumerate(qs):
        drop_caches()
        cold, page = c.search(q)
        warm = min(c.search(q)[0] for _ in range(5))
        rows.append({"query_id": i, "query_bytes": len(q.encode()), "cold_ms": round(cold, 2),
                     "warm_ms": round(warm, 2), "hits": len(page["hits"]), "partial": page["partial"]})
    after = d.sample()
    d.stop()
    cold_ms, warm_ms = [r["cold_ms"] for r in rows], [r["warm_ms"] for r in rows]
    summary = {
        "entries": sum(r["files"] for r in st["roots"]),
        "endpoint_after_cold_start_s": round(endpoint, 2),
        "status_epoch_at_connect": st["epoch"],
        "first_query_after_cold_start_ms": round(first_ms, 2),
        "ready_after_cold_start_s": round(ready_s, 2),
        "cold": {"p50_ms": pct(cold_ms, 50), "p95_ms": pct(cold_ms, 95), "max_ms": max(cold_ms)},
        "warm": {"p50_ms": pct(warm_ms, 50), "p95_ms": pct(warm_ms, 95), "max_ms": max(warm_ms)},
        "daemon_read_mb_total": round(after.get("cg_read", 0) / MB, 1),
        "per_query": rows,
    }
    save(args, [], summary)


def cmd_scenario(args):
    """The daemon side of the FIL-27 7 Oct session: restart with an existing
    index, then search-as-you-type, a 40k-file create+delete, and idle."""
    drop_caches()
    d = Daemon(args, "fxq-scenario")
    s = Sampler(d)
    s.phase = "launch"
    s.start()
    c = d.connect()
    time.sleep(15)
    s.phase = "search"
    words = ["report", "invoice", "package.json", "東京", "config", "readme"]
    typed = []
    for w in words:
        for k in range(1, len(w) + 1):
            ms, page = c.search(w[:k])
            typed.append(ms)
            time.sleep(0.12)
        time.sleep(1)
    s.phase = "churn40k"
    top = os.path.join(args.root, ".scenario-churn")
    for k in range(40000):
        dd = os.path.join(top, f"d{k // 1000:02d}")
        if k % 1000 == 0:
            os.makedirs(dd, exist_ok=True)
        open(os.path.join(dd, f"f{k:05d}.txt"), "w").close()
    time.sleep(5)
    shutil.rmtree(top)
    time.sleep(10)
    s.phase = "idle"
    time.sleep(args.idle)
    s.stop()
    stop_secs, final = d.stop()
    summary = {
        "phases": {p: phase_stats(s.rows, p) for p in ("launch", "search", "churn40k", "idle")},
        "typing": {"keystrokes": len(typed), "p50_ms": pct(typed, 50), "p95_ms": pct(typed, 95),
                   "max_ms": round(max(typed), 2)},
        "builds": published(d.log_lines()),
        "group_memory_peak_mb": round(final["cg_peak"] / MB, 1),
        "sigterm_exit_seconds": round(stop_secs, 2),
    }
    save(args, s.rows, summary)


def cmd_capped(args):
    """Run COMMAND in a memory cgroup capped at --limit-mb (no swap here, so
    anonymous memory over the cap is OOM-killed; file pages are reclaimed).
    Prints one JSON line: the command's own last stdout line plus the run."""
    name = f"fxq-cap-{os.getpid()}"
    cg_create(name, args.limit_mb * MB if args.limit_mb else None)
    joins = "; ".join(f"echo $$ > {cg_path(c, name)}/cgroup.procs" for c in CONTROLLERS)
    if args.cold:
        drop_caches()
    t = time.perf_counter()
    import tempfile
    with tempfile.TemporaryFile() as fo, tempfile.TemporaryFile() as fe:
        # `sh` execs COMMAND, so wait4 on this pid reports COMMAND's own peak RSS.
        p = subprocess.Popen(["sh", "-c", joins + '; exec "$@"', "sh"] + args.command, stdout=fo, stderr=fe)
        _, status, usage = os.wait4(p.pid, 0)
        wall = time.perf_counter() - t
        p.returncode = os.waitstatus_to_exitcode(status)
        fo.seek(0)
        fe.seek(0)
        out, err = fo.read(), fe.read()
    stat = cg_sample(name)
    oom = kv(read(cg_path("memory", name) + "/memory.oom_control")).get("oom_kill", 0)
    lines = [l for l in out.decode(errors="replace").splitlines() if l.startswith("{")]
    cg_remove(name)
    rec = {"label": args.label, "limit_mb": args.limit_mb, "exit": p.returncode, "wall_s": round(wall, 2),
           "maxrss_mb": round(usage.ru_maxrss / 1024, 1),
           "group_peak_mb": round(stat["cg_peak"] / MB, 1), "failcnt": stat["cg_failcnt"], "oom_kills": oom,
           "cpu_s": round(stat["cg_cpu_s"], 2),
           "result": json.loads(lines[-1]) if lines else None,
           "stderr_tail": err.decode(errors="replace").strip().splitlines()[-1:] if p.returncode else []}
    os.makedirs(os.path.join(args.out, "capped"), exist_ok=True)
    with open(os.path.join(args.out, "capped", "runs.jsonl"), "a") as f:
        f.write(json.dumps(rec) + "\n")
    print(json.dumps(rec))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["startup", "churn", "cold", "scenario", "capped"])
    ap.add_argument("--root")
    ap.add_argument("--data")
    ap.add_argument("--limit-mb", type=int, default=0)
    ap.add_argument("--label", default="")

    ap.add_argument("--out", default=os.path.join(REPO, "target", "qualify"))
    ap.add_argument("--idle", type=int, default=600)
    ap.add_argument("--minutes", type=float, default=65)
    ap.add_argument("--settle", type=int, default=120)
    ap.add_argument("--cold", action="store_true")
    ap.add_argument("--ready-timeout", type=float, default=3600)
    argv = sys.argv[1:]
    split = argv.index("--") if "--" in argv else len(argv)
    args = ap.parse_args(argv[:split])
    args.command = argv[split + 1:]
    if args.cmd == "capped":
        if not args.command:
            ap.error("capped needs -- COMMAND")
        return cmd_capped(args)
    if not (args.root and args.data):
        ap.error("--root and --data are required")
    args.root, args.data = os.path.abspath(args.root), os.path.abspath(args.data)
    os.makedirs(args.data, exist_ok=True)
    {"startup": cmd_startup, "churn": cmd_churn, "cold": cmd_cold, "scenario": cmd_scenario}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())

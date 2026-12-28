#!/usr/bin/env python3
"""macOS live-volume qualification of the index daemon (FIL-7).

The macOS counterpart of `qualify_linux.py`: `filex-indexd` alone, on the real
roots from your filex settings, with a private HOME and data directory so the
installed filex and its index are untouched. Memory is phys_footprint, what
Activity Monitor shows. No root needed.

  qualify_macos.py startup [--idle 60]   empty index -> indexed -> idle
  qualify_macos.py cold                  restart + 37 queries with the index out of the page cache
  qualify_macos.py churn [--minutes 5]   file churn, one query a second

`cold` and `churn` reuse `startup`'s index. "Cold" evicts the index files with
msync(MS_INVALIDATE) and checks with mincore. The kernel's directory cache stays
warm: only a reboot (or `sudo purge`) empties that, so for the reboot number run
`startup` straight after logging in. Output holds aggregates only, never names.
"""
import argparse, ctypes, importlib.util, json, mmap, os, shutil, signal, subprocess, threading, time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(f"fx_{name}", HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


prof, linux = load("profile"), load("qualify_linux")
DAEMON = HERE.parent / "target/release/filex-indexd"
SETTINGS = Path.home() / "Library/Application Support/filex/settings.json"
MB = 2**20
libc = ctypes.CDLL(None, use_errno=True)
libc.mmap.restype = ctypes.c_void_p
libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t] + [ctypes.c_int] * 3 + [ctypes.c_int64]
for f, extra in (("msync", ctypes.c_int), ("mincore", ctypes.c_void_p), ("munmap", None)):
    getattr(libc, f).argtypes = [ctypes.c_void_p, ctypes.c_size_t] + ([extra] if extra else [])


def evict(paths):
    """Drop files from the page cache; returns the fraction still resident."""
    resident = total = 0
    for path in paths:
        size = path.stat().st_size
        if not size:
            continue
        with open(path, "rb") as f:
            at = libc.mmap(None, size, mmap.PROT_READ, mmap.MAP_SHARED, f.fileno(), 0)
        if at in (None, ctypes.c_void_p(-1).value):
            raise OSError(ctypes.get_errno(), f"mmap {path.name}")
        libc.msync(at, size, 0x0002)  # MS_INVALIDATE
        pages = (size + mmap.PAGESIZE - 1) // mmap.PAGESIZE
        vec = (ctypes.c_ubyte * pages)()
        libc.mincore(at, size, vec)
        libc.munmap(at, size)
        resident, total = resident + sum(v & 1 for v in vec), total + pages
    return resident / max(total, 1)


class Daemon(threading.Thread):
    """The daemon plus a sampler of its footprint and its segment worker's."""

    live = None

    def __init__(self, home, period=0.05):
        super().__init__(daemon=True)
        self.index, self.period = home / "index", period
        self.rows, self.phase, self.client, self.halt = [], "start", None, threading.Event()
        self.t0 = time.time()
        self.proc = subprocess.Popen([str(DAEMON), "--data-dir", str(self.index)],
                                     env=dict(os.environ, HOME=str(home), RUST_LOG="filex=info"),
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        Daemon.live = self
        self.start()

    def run(self):
        kids = (ctypes.c_int * 64)()
        while not self.halt.wait(self.period):
            own = prof.rusage(self.proc.pid)
            if own is None or self.proc.poll() is not None:
                continue
            n = prof.lib.proc_listchildpids(self.proc.pid, kids, ctypes.sizeof(kids))
            worker = [r for r in map(prof.rusage, kids[:max(n, 0)]) if r]
            self.rows.append(dict(
                t=time.time() - self.t0, phase=self.phase, own=own.phys_footprint / MB, rss=own.resident_size / MB,
                worker=sum(r.phys_footprint for r in worker) / MB,
                cpu=(own.user_time + own.system_time) * prof.TICK_NS / 1e9,
                written=own.diskio_byteswritten / MB, wakeups=own.pkg_idle_wkups + own.interrupt_wkups))

    def connect(self, wait=60):
        while time.time() - self.t0 < wait:
            if self.proc.poll() is not None:
                raise RuntimeError("daemon exited: is another one using this index?")
            try:
                self.client = linux.Client(str(self.index))
                self.client.status()
                return time.time() - self.t0
            except (OSError, ValueError, KeyError, RuntimeError):
                time.sleep(0.01)
        raise RuntimeError("daemon did not come up")

    def stop(self):
        t = time.time()
        self.proc.send_signal(signal.SIGTERM)
        self.proc.wait(20)
        self.halt.set()
        self.join()
        return round(time.time() - t, 2)

    def stats(self, phase):
        r = [x for x in self.rows if x["phase"] == phase]
        a, b = r[0], r[-1]
        secs = b["t"] - a["t"]
        return {"seconds": round(secs, 1),
                "cpu_pct": round(100 * (b["cpu"] - a["cpu"]) / secs, 2),
                "footprint_avg_mb": round(sum(x["own"] for x in r) / len(r), 1),
                "footprint_peak_mb": round(max(x["own"] for x in r), 1),
                "footprint_end_mb": round(b["own"], 1), "rss_end_mb": round(b["rss"], 1),
                "worker_peak_mb": round(max(x["worker"] for x in r), 1),
                "combined_peak_mb": round(max(x["own"] + x["worker"] for x in r), 1),
                "written_mb": round(b["written"] - a["written"], 1),
                "wakeups_per_s": round((b["wakeups"] - a["wakeups"]) / secs, 1)}


def builds(home, since):
    since = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(int(since)))
    lines = []
    for path in sorted((home / "Library/Application Support/filex/logs").glob("filex-indexd*")):
        lines += [l for l in path.read_text(errors="replace").splitlines() if l[:19] >= since]
    return linux.published(lines)


def queries(client, before=lambda: None):
    out = []
    for q in linux.fixtures():
        before()
        out.append(client.search(q)[0])
    return {f"p{p}_ms": linux.pct(out, p) for p in (50, 95, 100)}


def startup(args, home):
    shutil.rmtree(home, ignore_errors=True)
    support = home / "Library/Application Support/filex"
    support.mkdir(parents=True)
    shutil.copy(SETTINGS, support / "settings.json")
    d = Daemon(home)
    d.phase = "index"
    up = d.connect()
    status = linux.wait_ready(d.client)
    ready = time.time() - d.t0
    time.sleep(5)  # let the post-build purge land before calling it idle
    d.phase = "idle"
    time.sleep(args.idle)
    d.phase = "done"
    index_bytes = sum(p.stat().st_size for p in d.index.glob("*.fx2"))
    return d, {"uptime_h": round(uptime() / 3600, 1), "endpoint_s": round(up, 2), "ready_s": round(ready, 1),
               "files": sum(r["files"] for r in status["roots"]), "skipped": status.get("skipped"),
               "segment_mb": round(index_bytes / MB, 1), "index": d.stats("index"), "idle": d.stats("idle")}


def cold(args, home):
    index = lambda: list((home / "index").glob("*.fx2"))
    left = evict(index())
    d = Daemon(home)
    up = d.connect()
    while True:  # "Building index" until the saved index has loaded
        try:
            first = d.client.search("readme")[0]
            break
        except RuntimeError:
            time.sleep(0.01)
    answering = time.time() - d.t0
    linux.wait_ready(d.client)
    ready = time.time() - d.t0
    time.sleep(1)
    residency = []
    coldq = queries(d.client, lambda: residency.append(evict(index())))
    warm = min((queries(d.client) for _ in range(5)), key=lambda q: q["p95_ms"])
    return d, {"resident_after_evict": round(left, 3), "endpoint_s": round(up, 2),
               "first_answer_s": round(answering, 2), "first_query_ms": round(first, 1),
               "ready_s": round(ready, 1), "resident_before_queries_max": round(max(residency), 3),
               "cold": coldq, "warm": warm}


def churn(args, home):
    """Cache-like writes every second plus a 5,000-file install and delete a minute."""
    d = Daemon(home)
    d.connect()
    linux.wait_ready(d.client)
    time.sleep(2)
    d.phase = "churn"
    tree = Path.home() / "filex-qualify-churn"
    tree.mkdir()  # fails rather than touching an existing folder
    names, times, end, i = linux.fixtures(), [], time.time() + args.minutes * 60, 0
    try:
        while time.time() < end:
            tick = time.time()
            (tree / f"cache-{i}").touch()
            (tree / f"cache-{i - 5}").unlink(missing_ok=True)
            if i % 60 == 5:
                prof.make_tree(tree / "pkg", 5000, 50)
            if i % 60 == 35:
                shutil.rmtree(tree / "pkg", ignore_errors=True)
            times.append(d.client.search(names[i % len(names)])[0])
            i += 1
            time.sleep(max(0, 1 - (time.time() - tick)))
    finally:
        shutil.rmtree(tree)
    d.phase = "settle"
    time.sleep(30)
    d.phase = "done"
    return d, {"queries": len(times), **{f"p{p}_ms": linux.pct(times, p) for p in (50, 95, 100)},
               "churn": d.stats("churn"), "settle": d.stats("settle")}


def uptime():
    boot = subprocess.run(["sysctl", "-n", "kern.boottime"], capture_output=True, text=True).stdout
    return time.time() - int(boot.split("sec = ")[1].split(",")[0])


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cmd", choices=["startup", "cold", "churn"])
    ap.add_argument("--home", type=Path, default=HERE.parent / "target/qualify-macos",
                    help="private HOME; `startup` deletes and recreates it")
    ap.add_argument("--idle", type=float, default=60)
    ap.add_argument("--minutes", type=float, default=5)
    args = ap.parse_args()
    home = args.home.resolve()
    try:
        d, summary = {"startup": startup, "cold": cold, "churn": churn}[args.cmd](args, home)
    finally:  # never leave a daemon behind
        exit_s = Daemon.live.stop() if Daemon.live else None
    summary["exit_s"] = exit_s
    summary["builds"] = builds(home, d.t0)
    print(json.dumps(summary, indent=1))


if __name__ == "__main__":
    main()

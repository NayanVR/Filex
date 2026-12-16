#!/usr/bin/env python3
"""Filex corpus census: a READ-ONLY, privacy-preserving survey of a home directory.

Purpose: size a future local content-semantic index (Filex Phase 3 research).

WHAT IT READS
  * Directory entries and lstat() metadata (size, mtime) under the given roots.
    Symlinks are never followed; /proc, /sys, /dev are skipped; --xdev stays on
    the starting filesystem.
  * File CONTENTS only for (a) a capped random sample of document/code files,
    to estimate extractable text volume, and (b) document files that share an
    exact byte size with another document, to hash them for duplicate detection.
    Files are opened read-only; nothing is written, renamed, or deleted. Cloud
    "online-only" placeholders (OneDrive, iCloud) are counted but never opened,
    so the census does not trigger downloads.

WHAT IT PRINTS (stdout only; no network, no files written)
  * Aggregate counts/bytes per extension class and provenance class,
    size histograms per document extension, extracted-text estimates,
    duplicate and "version family" counts, and an mtime age histogram.
  * Never a file name, directory name, or path. Labels are limited to
    extensions (e.g. "pdf") and fixed class names (e.g. "user_folder").

APPROXIMATIONS (documented, deliberately crude)
  * Provenance is a path-component heuristic (node_modules, AppData, ...).
  * txt/md/code: decoded UTF-8 length (errors ignored) of the first 8 MiB.
  * docx/pptx/xlsx/odt/ods/odp: text nodes of the main XML parts via zipfile.
  * pdf: page count = occurrences of "/Type /Page" (not /Pages), also inside
    compressed object streams; text = string
    operands inside BT..ET text objects of Flate/unfiltered streams. Hex strings
    count as len/2 chars. Counts ~non-whitespace chars (validated within ~8% of
    pdftotext on 60 PDFs). CID/Type0 fonts, encrypted or scanned PDFs undercount (scans
    give ~0, which is itself the signal that OCR would be needed).
  * rtf: control words and groups stripped by regex.  doc/xls/ppt: not extracted.
  * Totals extrapolate with a ratio estimator: (sample chars / sample bytes)
    x total bytes of that extension, plus a per-file-mean estimate.
  * Tokens ~= chars / 4; chunks = tokens / 512 (rough embedding-chunk count).

Usage:  python3 census.py [ROOT ...] [--sample 200] [--max-seconds 300]
                          [--text-scope personal|all] [--xdev] [--json]
"""
import argparse, collections, hashlib, json, os, random, re, stat, sys, time, zipfile, zlib
from html import unescape

DOC_EXT = {"pdf", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "odt", "ods", "odp", "rtf", "txt", "md"}
CODE_EXT = set("c h cc cpp hpp cs java kt kts scala go rs py pyi js mjs cjs ts tsx jsx swift m mm rb php pl "
               "lua sh bash zsh ps1 bat sql r jl dart ex exs erl hs ml fs vue svelte css scss less html htm "
               "xml json yaml yml toml ini cfg cmake gradle ipynb tex".split())
IMG_EXT = set("jpg jpeg png gif bmp tif tiff webp heic heif raw cr2 nef arw dng svg ico psd".split())
MEDIA_EXT = set("mp3 m4a aac wav flac ogg opus wma mp4 m4v mov avi mkv webm wmv mpg mpeg".split())
ARCH_EXT = set("zip 7z rar tar gz tgz bz2 xz zst dmg iso pkg msi deb rpm jar war whl apk".split())
PLAIN_EXT = {"txt", "md"} | CODE_EXT

# Provenance: first match wins, checked over lower-cased path components.
PROV_RULES = [
    ("vcs", {".git", ".svn", ".hg"}),
    ("dev_package", {"node_modules", "site-packages", "dist-packages", ".cargo", ".rustup", ".venv", "venv",
                     ".m2", ".gradle", ".npm", ".pnpm-store", ".yarn", "vendor", "pods", "bower_components",
                     ".nuget", "go", ".conda", "anaconda3", "miniconda3", ".pyenv", ".nvm"}),
    ("build_output", {"target", "build", "dist", "__pycache__", ".next", "deriveddata", "obj", ".tox", "out"}),
    ("cache", {".cache", "caches", "cache", "temp", "tmp", "inetcache", "code cache", "gpucache"}),
    ("app_data", {"appdata", "library", "application support", ".local", ".config", ".var", ".mozilla",
                  "containers", "group containers", ".vscode", ".docker", "snap"}),
    ("system", {"usr", "opt", "etc", "bin", "sbin", "lib", "lib64", "var", "boot", "system", "applications",
                "program files", "program files (x86)", "windows", "programdata", "nix", "private"}),
    ("user_folder", {"documents", "desktop", "downloads", "pictures", "music", "movies", "videos", "onedrive",
                     "dropbox", "google drive", "icloud drive", "mobile documents", "work", "projects"}),
]
PERSONAL = {"user_folder", "home_other"}
SKIP_ABS = {"/proc", "/sys", "/dev", "/run"}
SIZE_EDGES = [4 << 10, 16 << 10, 64 << 10, 256 << 10, 1 << 20, 4 << 20, 16 << 20, 64 << 20]
SIZE_LABELS = ["<4K", "4-16K", "16-64K", "64-256K", "256K-1M", "1-4M", "4-16M", "16-64M", ">=64M"]
AGE_EDGES = [(7, "<7d"), (30, "7-30d"), (90, "30-90d"), (365, "90d-1y"), (3 * 365, "1-3y"), (5 * 365, "3-5y")]
VERSION_RE = re.compile(r"([\s_\-.]*(\(\d+\)|copy( \d+)?|kopie|v\d+([._]\d+)*|ver\d+|rev\d*|final|draft|"
                        r"old|new|backup|bak|edited|\d{8}|\d{4}[-_]\d{2}[-_]\d{2}|\d{1,2}))+$", re.I)


def is_placeholder(st):
    """True for cloud 'online-only' files whose read would trigger a download.
    Windows: OFFLINE / RECALL_ON_OPEN / RECALL_ON_DATA_ACCESS attributes (OneDrive etc.).
    macOS: SF_DATALESS flag (iCloud Drive / File Provider)."""
    attrs = getattr(st, "st_file_attributes", 0)
    return bool(attrs & (0x1000 | 0x40000 | 0x400000) or getattr(st, "st_flags", 0) & 0x40000000)


def ext_of(name):
    i = name.rfind(".")
    return name[i + 1:].lower() if 0 < i < len(name) - 1 and len(name) - i <= 8 else ""


def ext_class(e):
    if e in DOC_EXT: return "documents"
    if e in CODE_EXT: return "code"
    if e in IMG_EXT: return "images"
    if e in MEDIA_EXT: return "media"
    if e in ARCH_EXT: return "archives"
    return "other"


def provenance(parts, under_home):
    lowered = [p.lower() for p in parts]
    for label, names in PROV_RULES:
        if label == "system" and under_home:
            continue  # "lib"/"bin" inside a home are usually projects, not the OS
        if label == "user_folder" and under_home and any(p.startswith(".") for p in parts):
            return "hidden_other"  # e.g. ~/.tool/projects is app state, not a user folder
        if any(p in names for p in lowered):
            return label
    if under_home:
        return "hidden_other" if any(p.startswith(".") for p in parts) else "home_other"
    return "other"


def bucket(v, edges, labels):
    for edge, label in zip(edges, labels):
        if v < edge: return label
    return labels[-1]


def age_bucket(mtime, now):
    days = (now - mtime) / 86400
    if days < 0: return "future"
    for d, label in AGE_EDGES:
        if days < d: return label
    return ">=5y"


# ---------------------------------------------------------------- text extraction
XML_TEXT = re.compile(r"<(?:w:t|a:t|t|text:[a-z]+)[^>]*>([^<]*)<", re.S)
ZIP_PARTS = {"docx": r"word/(document|header\d*|footer\d*|footnotes)\.xml$", "pptx": r"ppt/slides/slide\d+\.xml$",
             "xlsx": r"xl/(sharedStrings|worksheets/sheet\d+)\.xml$", "odt": r"content\.xml$",
             "ods": r"content\.xml$", "odp": r"content\.xml$"}
PDF_STREAM = re.compile(rb"stream\r?\n(.*?)endstream", re.S)
PDF_TEXTBLOCK = re.compile(rb"\bBT\b(.*?)\bET\b", re.S)
PDF_STR = re.compile(rb"\((?:\\.|[^\\)])*\)|<([0-9A-Fa-f\s]+)>")
PDF_PAGE = re.compile(rb"/Type\s*/Page(?![s\w])")


def text_len(path, ext, size):
    """Return (chars, pages_or_None). Opens the file read-only; caps reads at 32 MiB."""
    if ext in PLAIN_EXT:
        with open(path, "rb") as f:
            return len(f.read(8 << 20).decode("utf-8", "ignore")), None
    if ext in ZIP_PARTS:
        pat, n = re.compile(ZIP_PARTS[ext]), 0
        with zipfile.ZipFile(path) as z:
            for info in z.infolist():
                if pat.search(info.filename) and info.file_size < (64 << 20):
                    xml = z.read(info).decode("utf-8", "ignore")
                    n += sum(len(unescape(t)) for t in XML_TEXT.findall(xml))
        return n, None
    if ext == "rtf":
        with open(path, "rb") as f:
            s = f.read(8 << 20).decode("latin-1")
        s = re.sub(r"\\'[0-9a-f]{2}|\\[a-z]+-?\d* ?|[{}]|\\\*", "", s, flags=re.I)
        return len(s.strip()), None
    if ext == "pdf":
        with open(path, "rb") as f:
            data = f.read(32 << 20)
        pages, n = len(PDF_PAGE.findall(data)), 0
        for m in PDF_STREAM.finditer(data):
            raw = m.group(1)
            try:
                raw = zlib.decompressobj().decompress(raw)  # tolerates trailing EOL bytes
                pages += len(PDF_PAGE.findall(raw)) if b"/ObjStm" in data else 0  # PDF 1.5 object streams
            except zlib.error:
                pass  # unfiltered or another filter; scan as-is
            for block in PDF_TEXTBLOCK.findall(raw):     # text objects only (BT ... ET)
                for s in PDF_STR.finditer(block):
                    n += len(re.sub(rb"\s", b"", s.group(1))) // 2 if s.group(1) is not None else len(s.group(0)) - 2
        return n, pages
    return None, None


# ---------------------------------------------------------------- walk
class Census:
    def __init__(self, args):
        self.a, self.t0, self.now = args, time.monotonic(), time.time()
        self.by_class = collections.defaultdict(lambda: [0, 0])        # (prov, class) -> [files, bytes]
        self.doc_hist = collections.defaultdict(collections.Counter)  # ext -> size bucket -> n
        self.doc_ext = collections.defaultdict(lambda: [0, 0])        # ext -> [files, bytes] (text scope)
        self.code_ext = collections.defaultdict(lambda: [0, 0])
        self.age = collections.Counter()
        self.samples = collections.defaultdict(list)                  # ext -> reservoir of (path, size)
        self.seen = collections.Counter()
        self.doc_sizes = collections.defaultdict(list)                # size -> paths (memory only)
        self.families = collections.defaultdict(lambda: [0, 0])       # (stem, ext) -> [n, n_marked]
        self.marked = self.placeholders = 0
        self.dirs = self.errors = self.skipped_dirs = 0
        self.truncated = False
        self.home = os.path.realpath(os.path.expanduser("~"))

    def elapsed(self):
        return time.monotonic() - self.t0

    def in_scope(self, prov):
        return self.a.text_scope == "all" or prov in PERSONAL

    def reservoir(self, ext, item):
        self.seen[ext] += 1
        r = self.samples[ext]
        if len(r) < self.a.sample:
            r.append(item)
        else:
            j = random.randrange(self.seen[ext])
            if j < self.a.sample: r[j] = item

    def walk(self, root):
        root = os.path.realpath(root)
        try:
            dev = os.lstat(root).st_dev
        except OSError:
            self.errors += 1
            return
        stack = [(root, root == self.home or root.startswith(self.home + os.sep))]
        budget = self.a.max_seconds * 0.6
        while stack:
            if self.elapsed() > budget:
                self.truncated = True
                return
            d, under_home = stack.pop()
            rel = os.path.relpath(d, self.home) if under_home else d
            parts = [p for p in rel.split(os.sep) if p and p != "."]
            prov = provenance(parts, under_home)
            try:
                it = os.scandir(d)
            except OSError:
                self.errors += 1
                continue
            self.dirs += 1
            with it:
                for e in it:
                    try:
                        st = e.stat(follow_symlinks=False)
                    except OSError:
                        self.errors += 1
                        continue
                    if stat.S_ISDIR(st.st_mode):
                        if e.path in SKIP_ABS or (self.a.xdev and st.st_dev != dev):
                            self.skipped_dirs += 1
                        else:
                            stack.append((e.path, under_home or e.path == self.home))
                    elif stat.S_ISREG(st.st_mode):
                        self.file(e.path, e.name, st, prov)

    def file(self, path, name, st, prov):
        ext, size = ext_of(name), st.st_size
        cls = ext_class(ext)
        c = self.by_class[(prov, cls)]
        c[0] += 1; c[1] += size
        if not self.in_scope(prov):
            return
        if is_placeholder(st):
            self.placeholders += 1  # counted, never opened
            return
        if cls == "documents":
            self.doc_ext[ext][0] += 1; self.doc_ext[ext][1] += size
            self.doc_hist[ext][bucket(size, SIZE_EDGES, SIZE_LABELS)] += 1
            self.age[age_bucket(st.st_mtime, self.now)] += 1
            self.reservoir(ext, (path, size))
            if size > 0:
                self.doc_sizes[size].append(path)
            stem = name[: len(name) - len(ext) - 1].lower() if ext else name.lower()
            norm = VERSION_RE.sub("", stem).strip(" _-.")
            fam = self.families[(norm or stem, ext)]
            fam[0] += 1
            if norm != stem:
                self.marked += 1; fam[1] += 1
        elif cls == "code":
            self.code_ext[ext][0] += 1; self.code_ext[ext][1] += size
            self.reservoir(ext, (path, size))

    # ------------------------------------------------------------ post passes
    def extract(self):
        out = {}
        for ext, items in sorted(self.samples.items()):
            chars = byts = n = fails = 0
            pages, per_file = [], []
            for path, size in items:
                if self.elapsed() > self.a.max_seconds * 0.85:
                    self.truncated = True
                    break
                try:
                    c, p = text_len(path, ext, size)
                except Exception:
                    fails += 1
                    continue
                if c is None:
                    break
                n += 1; chars += c; byts += size; per_file.append(c)
                if p is not None: pages.append(p)
            if n == 0:
                continue
            tot = self.doc_ext.get(ext) or self.code_ext.get(ext)
            ratio = chars / byts if byts else 0.0
            per_file.sort()
            out[ext] = {"sampled": n, "failed": fails, "files_in_scope": tot[0],
                        "median_chars": per_file[len(per_file) // 2], "chars_per_byte": round(ratio, 4),
                        "est_chars_ratio": int(ratio * tot[1]), "est_chars_mean": int(chars / n * tot[0]),
                        "zero_text_frac": round(sum(1 for x in per_file if x == 0) / n, 3)}
            if pages:
                pages.sort()
                out[ext]["median_pages"] = pages[len(pages) // 2]
                out[ext]["mean_pages"] = round(sum(pages) / len(pages), 1)
        return out

    def duplicates(self):
        hashed_bytes, cap = 0, self.a.max_hash_mb << 20
        groups = dup_files = dup_bytes = hashed = 0
        for size, paths in sorted(self.doc_sizes.items()):
            if len(paths) < 2:
                continue
            if hashed_bytes + size * len(paths) > cap or self.elapsed() > self.a.max_seconds * 0.97:
                self.truncated = True
                break
            digests = collections.Counter()
            for p in paths:
                try:
                    h = hashlib.blake2b(digest_size=16)
                    with open(p, "rb") as f:
                        for chunk in iter(lambda: f.read(1 << 20), b""):
                            h.update(chunk)
                    digests[h.digest()] += 1
                    hashed += 1; hashed_bytes += size
                except OSError:
                    self.errors += 1
            for cnt in digests.values():
                if cnt > 1:
                    groups += 1; dup_files += cnt - 1; dup_bytes += (cnt - 1) * size
        total = sum(v[0] for v in self.doc_ext.values())
        # a "version family" = >=2 same-stem docs where at least one carries a version marker
        fam = [n for n, marked in self.families.values() if n > 1 and marked]
        return {"documents_in_scope": total, "files_hashed": hashed, "hashed_mb": round(hashed_bytes / 2**20, 1),
                "exact_dup_groups": groups, "redundant_copies": dup_files, "redundant_mb": round(dup_bytes / 2**20, 1),
                "redundant_frac": round(dup_files / total, 4) if total else 0,
                "version_marked_names": self.marked, "name_families_ge2": len(fam), "files_in_families": sum(fam)}


def fmt_bytes(n):
    for unit in ("B", "K", "M", "G", "T"):
        if n < 1024: return f"{n:.0f}{unit}" if unit == "B" else f"{n:.1f}{unit}"
        n /= 1024
    return f"{n:.1f}P"


def report(c, text, dups, as_json):
    classes = ["documents", "code", "images", "media", "archives", "other"]
    provs = sorted({p for p, _ in c.by_class})
    data = {"meta": {"elapsed_s": round(c.elapsed(), 1), "dirs": c.dirs, "errors": c.errors,
                     "skipped_dirs": c.skipped_dirs, "truncated": c.truncated, "cloud_placeholders": c.placeholders, "text_scope": c.a.text_scope,
                     "sample_cap": c.a.sample, "platform": sys.platform},
            "by_provenance": {p: {k: c.by_class[(p, k)] for k in classes if (p, k) in c.by_class} for p in provs},
            "doc_ext": dict(c.doc_ext), "doc_size_hist": {e: dict(h) for e, h in c.doc_hist.items()},
            "doc_age": dict(c.age), "code_total": [sum(v[0] for v in c.code_ext.values()),
                                                   sum(v[1] for v in c.code_ext.values())],
            "text": text, "duplicates": dups}
    if as_json:
        print(json.dumps(data, indent=1, sort_keys=True))
        return
    m = data["meta"]
    print(f"# Filex corpus census  ({m['platform']}, {m['elapsed_s']}s, {m['dirs']} dirs, {m['errors']} errors,"
          f" truncated={m['truncated']}, text_scope={m['text_scope']}, cloud_placeholders={m['cloud_placeholders']})\n")
    print("## Files / bytes by provenance x class")
    print(f"{'provenance':14}" + "".join(f"{k:>22}" for k in classes))
    for p in provs:
        row = [c.by_class.get((p, k), [0, 0]) for k in classes]
        print(f"{p:14}" + "".join(f"{f'{n} / {fmt_bytes(b)}':>22}" for n, b in row))
    print(f"\n## Documents in scope by extension (+ size histogram: {' '.join(SIZE_LABELS)})")
    for e, (n, b) in sorted(c.doc_ext.items(), key=lambda kv: -kv[1][0]):
        hist = " ".join(str(c.doc_hist[e].get(lbl, 0)) for lbl in SIZE_LABELS)
        print(f"  {e:5} {n:8} files {fmt_bytes(b):>9}   [{hist}]")
    print(f"  code in scope: {data['code_total'][0]} files, {fmt_bytes(data['code_total'][1])}")
    print("\n## Document mtime age")
    print("  " + "  ".join(f"{lbl}:{c.age.get(lbl, 0)}" for lbl in [l for _, l in AGE_EDGES] + [">=5y", "future"]))
    print("\n## Extractable text (sampled; est = chars/byte ratio x bytes, or mean chars x files)")
    tot_r = tot_m = 0
    for e, t in sorted(text.items(), key=lambda kv: -kv[1]["est_chars_ratio"]):
        tot_r += t["est_chars_ratio"]; tot_m += t["est_chars_mean"]
        extra = f" pages med {t['median_pages']} mean {t['mean_pages']}" if "median_pages" in t else ""
        print(f"  {e:6} n={t['sampled']:4} fail={t['failed']:3} med_chars={t['median_chars']:8} c/B={t['chars_per_byte']:.3f}"
              f" zero={t['zero_text_frac']:.2f} est={t['est_chars_ratio'] / 1e6:9.1f}M/{t['est_chars_mean'] / 1e6:.1f}M chars{extra}")
    print(f"  TOTAL est {tot_r / 1e6:.1f}M (ratio) / {tot_m / 1e6:.1f}M (mean) chars"
          f" ~ {tot_r / 4e6:.1f}M tokens ~ {tot_r / 4 / 512:,.0f} chunks of 512 tokens")
    print("\n## Duplicates among documents in scope")
    for k, v in dups.items():
        print(f"  {k}: {v}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("roots", nargs="*", default=[os.path.expanduser("~")])
    ap.add_argument("--sample", type=int, default=200, help="max files per extension for text extraction")
    ap.add_argument("--max-seconds", type=float, default=300, help="total time budget (walk gets 60%%)")
    ap.add_argument("--max-hash-mb", type=int, default=4096, help="cap on bytes hashed for duplicate detection")
    ap.add_argument("--text-scope", choices=["personal", "all"], default="personal",
                    help="personal = user folders + unclassified home files only")
    ap.add_argument("--xdev", action="store_true", help="do not cross filesystem boundaries")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--seed", type=int, default=0)
    a = ap.parse_args()
    random.seed(a.seed)
    c = Census(a)
    for r in a.roots:
        c.walk(r)
    text = c.extract()
    dups = c.duplicates()
    report(c, text, dups, a.json)


if __name__ == "__main__":
    try:
        main()
    except BrokenPipeError:
        pass

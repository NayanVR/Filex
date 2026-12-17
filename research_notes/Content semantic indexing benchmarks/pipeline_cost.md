# Pipeline cost of local content indexing (measured)

Phase 3 research only. Nothing here touches the Filex code. Every number below was measured in this container unless it is labelled **assumption** or **placeholder**. Scripts, raw outputs and models are in `/tmp/claude-0/s/345747036881/scratchpad/content-bench/pipeline/`, which is a scratch dir: `scripts/`, `out/` (raw JSON/TSV), `rx/` (a Rust bench crate), `models/`, `docs/` (generated test documents) and `dl/` (downloads). Citations of the form "[out/x](local)" point to files in that dir.

**Hardware.** `lscpu`: Intel Xeon Processor @ 2.30 GHz, family 6, model 173 (Granite Rapids class), under KVM. 4 vCPUs (1 thread/core), AVX-512 (F/BW/VL/VNNI/BF16/FP16), AVX-VNNI, AMX (bf16/int8). L2 is 2 MiB/core; L3 is a 504 MiB shared slice. 15 GB RAM, no swap. Python 3.13, onnxruntime 1.32.0, Rust 1.100 (cargo 1.100.1).

**Energy.** `/sys/class/powercap` does not exist in this VM, so RAPL could not be read. All energy figures are therefore arithmetic from an **assumed** 5–10 W per fully busy core. No energy was measured.

**Contention caveat (important).** Other research agents shared these 4 vCPUs during the first session (load average 5–8). The container also rebooted twice, so the run was paused and resumed. I re-ran every timing table on a quiet machine (load below about 2, with no foreign process in `ps`) and report only those quiet numbers. The exception is the first 4-thread transformer rows, which stayed noisy. A contended first pass is kept in `out/embed_contended_run1.jsonl` and `out/embed.jsonl` for reference only. Single-thread CPU-seconds per chunk agreed within about 10% across the contended and quiet runs, which makes them the robust metric. Multi-thread wall numbers are less certain.

## Text extraction throughput by format

### Takeaway
Extraction is cheap next to embedding if you use the C/C++ engines. pdfium (pypdfium2) and MuPDF run at about 1–1.5 ms per PDF page, and raw zip+XML parsing of DOCX/XLSX/PPTX runs at about 0.1–1.5 ms per document. pdfminer.six is 20–40× slower than pdfium, at about 20–50 ms/page. pdf-extract (Rust) is about 5–15 ms/page. lopdf is fast on simple PDFs but garbles non-ASCII text, so it is not usable.

### Cited Findings
Inputs:
- Generated PDF/DOCX/PPTX/XLSX/MD from real English prose (rust-lang/book chapters, cloned from github.com) via reportlab, python-docx, python-pptx and openpyxl. The "100p" PDF came out at 72 A4 pages (about 4,230 chars/page). See [scripts/gen_docs.py](local).
- Real PDFs from github.com/py-pdf/sample-files (41 files, 11.7 MB). The main real document is `GeoTopo.pdf`: German LaTeX lecture notes, 117 pages, 5.3 MB, heavy maths.
- Timing is the mean over repeated warm runs of a single thread. The first call is excluded. See [out/q_extract_py.jsonl](local) and [out/q_rust.tsv](local).

PDF, ms per document (pages) → ms/page:

| file | pypdfium2 | PyMuPDF | pdfminer.six | pdfium-render (Rust, same libpdfium) | lopdf (Rust) | pdf-extract (Rust) |
|---|---|---|---|---|---|---|
| gen 1p (1 page, 3.6 KB) | 1.2 | 1.6 | 17.6 | 1.7 | 1.6 | 6.8 |
| gen 10p (8 pages) | 7.1 → 0.89/pg | 8.0 → 1.0/pg | 159 → 19.9/pg | 10.1 → 1.26/pg | 2.4 → 0.30/pg | 34.8 → 4.4/pg |
| gen 100p (72 pages, 223 KB, 305K chars) | 67 → **0.93/pg** | 72 → 1.0/pg | 1,575 → 21.9/pg | 96 → 1.34/pg | 20.7 → 0.29/pg | 338 → 4.7/pg |
| GeoTopo real (117 pages, 5.3 MB, ~150K chars) | 138 → **1.18/pg** | 155 → 1.32/pg | 5,960 → 50.9/pg | 138 → 1.18/pg | 325 → 2.78/pg | 1,723 → 14.7/pg |
| multicolumn real (3 pages, LaTeX) | 3.5 | 4.5 | 44 | 3.6 | 2.3 | 12.0 |

- Text throughput on gen_100p: pypdfium2 reaches about 4.5 MB/s of extracted text (305K chars in 67 ms), MuPDF about 4.2 MB/s, pdfminer about 0.19 MB/s.
- Over the whole py-pdf sample corpus (41 PDFs, 301 pages, mostly image/edge-case fixtures, warm), pypdfium2 took 383 ms in total: 1.27 ms/page, 30.5 MB/s of file bytes, 2 files failed to open. PyMuPDF took 406 ms: 1.35 ms/page, 1 failure. A cold run straight after a reboot took 915 ms for pdfium, so first-touch I/O dominates small corpora. Sources: [scripts/corpus_pdf.py](local), [out/q_corpus_pdf.txt](local).
- Quality spot check on GeoTopo p.21:
  - pdfium and pdf-extract keep umlauts and maths symbols (`Überdeckung`, `⇒`, `∩`).
  - lopdf `extract_text` drops them (`berdeckung`, `Rume`, `oen` for `offen`) and splits sub-scripts into letter soup. Its speed advantage on simple PDFs therefore does not count.
  - pdf-extract also panics or fails on some PDFs in general use. Here it handled all 5, but it was the slowest Rust option.
- pdfium-render's per-page `text().all()` was 0–45% slower than pypdfium2's `get_text_range` on the same libpdfium. It is likely a per-char API path, but I did not investigate.

OOXML and plain text, ms per document:

| file | python-docx / python-pptx / openpyxl (read_only) | raw zip + regex (Python) | raw zip + quick-xml (Rust) |
|---|---|---|---|
| docx 1p / 10p / 100p (300K chars) | 7.9 / 10.7 / 32.8 | 0.08 / 0.24 / 1.47 | 0.04 / 0.16 / 1.57 |
| pptx 1p / 10p / 100p (342 slides) | 3.6 / 11.3 / 76.3 | 0.20 / 1.01 / 8.6 | 0.09 / 0.67 / 6.1 |
| xlsx 1p / 10p / 100p | 2.3 / 4.9 / 24.5 | 0.07 / 0.27 / 2.16 | 0.03 / 0.20 / 1.79 |
| md 1p / 10p / 100p (UTF-8 read) | — | 0.008 / 0.020 / 0.175 (≈1.7 GB/s) | — |

- Raw zip+XML is 10–100× faster than the object-model libraries, with the same character counts (±2%). python-docx has about 8 ms of fixed per-file overhead (package/part loading), which dominates small documents. Source: [out/q_extract_py.jsonl](local).

### Inferences
- With pdfium, a typical 10 KB-of-text PDF (2–4 pages) costs about 3–5 ms CPU to extract, and an Office file costs well under 1 ms with a raw parser. That is 1–2 orders of magnitude below embedding the same text with a transformer (next sections). Extraction is not the bottleneck unless pdfminer-class pure-Python parsers are used. With pdfminer, a 3-page PDF costs about 60–150 ms, which is the same order as 12-layer int8 embedding of its chunks.
- For a Rust implementation, the measured choice is pdfium (via pdfium-render, binding a shipped libpdfium) or MuPDF. MuPDF is AGPL, which is a licensing issue for Filex; pdfium is BSD/Apache. The pure-Rust crates are either slow (pdf-extract) or lossy (lopdf).

### Gaps
- No scanned/image-only PDFs were timed. OCR is out of scope here and would be 100–1000× costlier per page.
- No real-world DOCX/XLSX/PPTX files were obtained. All OOXML is generated, so it has simpler XML than Word-authored files, with fewer runs per paragraph.
- Extraction memory was not measured separately.

## FastCDC chunking and dedup on version families

### Takeaway
On 2,392 real successive versions of 60 rust-lang/book chapter files, content-defined chunking at about 1.5 KB means re-embedding about 31% of a new version's chunks per commit, versus 66% for fixed-size chunks. A single-paragraph edit touches about 1.1–1.25 chunks with CDC, versus about 6 of about 10.5 with fixed-size. CDC throughput is about 860 MB/s in Rust including hashing, so its cost is effectively zero.

### Cited Findings
Corpus: `git log` history of `src/ch*.md` in rust-lang/book (cloned from github.com). Each distinct version of each of the first 60 chapter files (by path order) gives 2,392 versions and 34.7 MB. Chunkers:
- **cdc**: pip `fastcdc` 1.7.0, min/avg/max 512/1536/4096 bytes.
- **fixed**: 1,536-byte windows.
- **para**: paragraphs packed greedily to about 1.5 KB.

Sources: [scripts/dedup.py](local), [out/dedup.json](local).

| metric | CDC | fixed | paragraph-pack |
|---|---|---|---|
| mean chunk size | 1,523 B | 1,459 B | 1,316 B |
| dedup across all versions (chunks / bytes) | 71.1% / 67.7% | 37.6% / 38.8% | 70.8% / 70.6% |
| chunks of version *k* not present in version *k−1* (re-embed fraction per revision; chunks / bytes) | **30.6% / 34.3%** | 66.0% / 64.8% | 31.1% / 31.4% |
| synthetic edit, insert 1 sentence: new chunks (mean, max) of ~10–12 | **1.25, 3** | 5.99, 25 | 1.79, 12 |
| synthetic edit, replace 1 word | **1.11, 3** | 6.26, 25 | 1.06, 4 |
| synthetic edit, delete 1 paragraph | **1.23, 3** | 6.31, 26 | 2.53, 16 |
| Python throughput (chunking only) | 964 MB/s (Cython) | 2,603 MB/s | 114 MB/s |

- The synthetic edits are 5 trials × 36 latest-version files over 8 KB, so 180 trials per cell.
- Python CDC plus a BLAKE2b-96 per-chunk hash ran at 397 MB/s.
- Rust `fastcdc` 3.x (v2020) with xxh3 per chunk did 34.7 MB in 40.2 ms warm, which is **862 MB/s**. The cold run straight after a reboot was 154 ms. It produced 15,903 chunks (mean about 2.2 KB), against 22,757 for the Python package with the same min/avg/max, because the two implementations normalise the cut mask differently. Source: [out/q_rust.tsv](local).

### Inferences
- The 71% "dedup across versions" figure applies only if every historical version is on disk, as with `report_v1…v7.docx` style folders. A file explorer normally indexes the current state, so the figure that matters for ongoing cost is the **re-embed fraction per edit**. CDC is about 2× better than fixed chunking per real revision (31% vs 66%) and about 5× better for a small local edit (1.2 vs 6 chunks).
- A paragraph-aware packer matches CDC on real revisions and on word edits, and it gives semantically cleaner boundaries for an embedder. It is worse on structural edits (deleting a paragraph shifts packing downstream: mean 2.5, max 16 chunks). A hybrid is the best design: CDC-style content-anchored cut points snapped to paragraph or sentence breaks.
- Initial-index dedup on a user's current files is a different number. The sibling census found about 27% redundant exact copies in this container and about 7% in the cargo/rustup doc subset. It also cites the literature, which puts whole-file dedup at about 10–25% of work. See `corpus_census.md` in this folder. I use 15% (range 10–25%) as a placeholder below.

### Gaps
- Markdown in a software book is a favourable version family (small, frequent edits). Office documents re-saved by Word can rewrite unrelated XML, but CDC runs on *extracted text*, so that should not matter. This is untested here.
- No near-duplicate (different file, small edits) corpus from real users was available. The synthetic edits stand in for it.

## Static vs transformer embedding throughput

### Takeaway
At 400-token chunks on one core, real MiniLM-L6 fp32 costs about 94–97 ms/chunk and int8 about 36–40 ms. A 12-layer/384 proxy (bge-small shape) costs about 165–172 ms fp32 and 77–79 ms int8. A static (model2vec-style) embedder costs about 0.03 ms per chunk, including tokenization. That is roughly **1,200× cheaper than int8 MiniLM and 2,500× cheaper than a 12-layer int8 model**. Batching does not help on CPU at this sequence length. Four 1-thread workers scale almost linearly, to 100 chunks/s for MiniLM int8.

### Cited Findings
Setup:
- Real weights: `all-MiniLM-L6-v2` ONNX from `chroma-onnx-models.s3.amazonaws.com` (90 MB fp32).
- **12-layer proxy (clearly labelled):** huggingface.co is blocked, so no real bge-small weights could be fetched. I built a 12-layer graph by duplicating MiniLM's 6 encoder layers (ONNX graph surgery, shared weights). Its FLOPs match a 12-layer/384-hidden/12-head BERT (bge-small/e5-small shape), but its outputs are meaningless. Shared weights may slightly flatter cache behaviour, although the 33M params fit in L3 regardless.
- int8 = `onnxruntime.quantization.quantize_dynamic` (QInt8 weights).
- "opt" = ORT transformers optimizer fusion (Attention ×6, BiasGelu, SkipLayerNorm).
- Inputs are real token IDs from the rust-book text, 398 WordPiece tokens + CLS/SEP = 400. There is no padding, so batch padding waste is excluded.
- Each (model, threads, batch) combination ran in its own process, so peak RSS is per configuration.
- Sources: [scripts/embed_bench.py](local), [out/q_embed.jsonl](local), [out/embed_rerun1t.jsonl](local), [out/embed_quiet.jsonl](local), [out/qpar*.json](local).

Transformer, 400-token chunks, quiet machine (ms per chunk wall | chunks/s | CPU-s per chunk | peak RSS MB):

| model | 1 thr bs1 | 1 thr bs8 | 1 thr bs32 | 4 thr bs1 | 4 thr bs8 | 4 thr bs32 |
|---|---|---|---|---|---|---|
| MiniLM-L6 fp32 (real) | 94 / 10.7 / 0.096 / 273 | 117 / 8.6 / 0.137 / 489 | 106 / 9.4 / 0.168 / 1,332 | 31–33 / 30.5–32.7 / 0.12–0.13 / 274 | 49 / 20.5 / 0.14 / 489 (noisy) | 64 / 15.6 / 0.20 / 1,332 |
| MiniLM-L6 int8 (real) | **36 / 28.0 / 0.036** / 274 | 46 / 21.7 / 0.050 / 434 | 61 / 16.3 / 0.080 / 1,298 | 15.6 / 63.9 / 0.062 / 274 | 14.6 / 68.3 / 0.060 / 450 | 22 / 45.3 / 0.086 / 1,312 |
| MiniLM-L6 fp32 fused | 87 / 11.5 / 0.089 / 274 | 97 / 10.3 / 0.112 / 360 | 109 / 9.2 / 0.167 / 784 | 27 / 37.1 / 0.108 / 274 | 27 / 37.6 / 0.110 / 360 | 28 / 36.2 / 0.130 / 784 |
| MiniLM-L6 int8 fused | 43 / 23.2 / 0.044 / 274 | 59 / 17.0 / 0.065 / 301 | 61 / 16.3 / 0.083 / 744 | 14.8 / 67.8 / 0.059 / 274 | 15.6 / 64.3 / 0.063 / 300 | 17.9 / 55.8 / 0.080 / 744 |
| 12L proxy fp32 | 164 / 6.1 / 0.172 / 274 | 193 / 5.2 / 0.242 / 513 | 227 / 4.4 / 0.331 / 1,354 | 58 / 17.2 / 0.232 / 274 | 63 / 15.9 / 0.275 / 513 | 69 / 14.6 / 0.363 / 1,354 |
| 12L proxy int8 | 77 / 13.0 / 0.079 / 274 | 123 / 8.1 / 0.138 / 434 | 114 / 8.8 / 0.184 / 1,297 | 28 / 35.5 / 0.113 / 273 | 35 / 28.6 / 0.147 / 449 | 37 / 26.7 / 0.179 / 1,311 |

- Tokens/s = chunks/s × 400. For example, MiniLM int8 at 1 thread is about 11,200 tokens/s, and at 4 threads bs8 about 27,300 tokens/s.
- **Four independent 1-thread int8 processes** (quiet): MiniLM-L6 gave 24.6 + 25.7 + 25.7 + 24.6 = **100.6 chunks/s** aggregate (about 40,000 tokens/s), roughly 90% of 4 × the 1-thread rate. The 12L proxy gave 50.2 chunks/s aggregate. Process-level parallelism beat ORT intra-op threading for int8 (64–68 chunks/s).
- Sequence-length sweep, MiniLM-L6, 1 thread bs1 (contended pass, so treat it as relative). Attention's quadratic term makes truncation better than linear. Source: [out/embed_seq.jsonl](local).

  | seq len | fp32 ms/chunk | int8 ms/chunk |
  |---|---|---|
  | 128 | 26.5 | 7.8 |
  | 256 | 50.5 | 18.4 |
  | 512 | 112 | 61 |

- Static embedder (model2vec-style, **random table proxy**): potion-base-8M could not be downloaded (huggingface.co blocked). I used `model2vec` 0.13 `StaticModel` (its Rust backend) with a random 30,522×256 fp32 table and the real bert-base-uncased WordPiece tokenizer from the MiniLM package. Real potion-base-8M has 29,528×256, so it is the same shape class. Output was verified equal to the manual mean-of-rows (cos 0.99999988). Throughput is independent of the weight values. Sources: [scripts/static_bench.py](local), plus inline runs.
  - 3,865 unique ~1,479-char chunks (about 370 tokens each).
  - 1 thread: 27k–35k chunks/s, with **0.030 ms CPU per chunk**, which is about 10M tokens/s.
  - 4 threads: 60k–82k chunks/s.
  - Peak RSS 216 MB, mostly the Python process, numpy and the 31 MB table.
  - HF `tokenizers` WordPiece alone gives 2,000–2,500 chunks/s single-threaded and about 5,000–6,500 batch-parallel. model2vec's Rust backend tokenizes faster than HF `encode_batch`.
  - Pure numpy gather+mean pooling without tokenization ran at about 19,000 chunks/s.
- Text statistics: rust-book prose gives 3.7 chars per WordPiece token, so a 400-token chunk is about 1,480 chars.
- Peak RSS grows with batch: 1-thread bs32 at 400 tokens reaches about 1.3 GB, mostly attention activations (12 heads × 32 × 400² × 4 B ≈ 245 MB per layer) plus the ORT arena. Fusion cuts this to about 750–800 MB. bs1 stays at about 275 MB.
- int8 fidelity check (random token IDs, mean-pooled): cos vs fp32 was 0.91 for MiniLM and 0.79–0.81 for the 12L proxy. This is an adversarial input and not a retrieval-quality measure. Quality belongs to the sibling "quality" notes.

### Inferences
- On a CPU at 400 tokens, bs1 per process is the right shape. Larger batches *lower* throughput (attention memory traffic) and multiply RSS. For a background indexer: one or two 1-thread int8 workers, bs1, about 275 MB each.
- CPU-second costs used below: 12L fp32 0.172, 12L int8 0.079, MiniLM fp32 0.096, MiniLM int8 0.036, static 0.00003 CPU-s per 400-token chunk.
- The static embedder is cheap enough to embed every chunk of 300K documents (about 2M chunks) in about 60 CPU-seconds. The transformer, not extraction, is where the budget goes.
- AMX/VNNI are present, but I did not verify whether ORT 1.32's default CPU EP used AMX-int8 kernels. Consumer laptops lack AMX, so int8 there may gain less than the 2.2–2.7× measured here. Expect roughly 1.5–2.5× from VNNI on recent Intel/AMD and less on Apple via ORT CPU.

### Gaps
- No real bge-small or potion weights (HF blocked). The 12L and static numbers are speed proxies only.
- No GPU/NPU/CoreML/DirectML measurements (not available in this container).
- No measurement on consumer hardware. Laptop cores at thermal limits will be slower than these server cores.

## Provenance split (method demo on this container)

### Takeaway
On this **dev container (not a user machine)**, path rules classify 99.9% of 300K text-bearing files (4.67 GB) as packages, system files, caches or tooling. Only 276 files (4.2 MB) look user-authored, and essentially all of those are the Filex repo. The walk plus classification over 481K files took about 3 s warm. The demo shows the filter is cheap and decisive. The 0.09% is not a population estimate.

### Cited Findings
Method: `os.walk('/')` skipping /proc, /sys, /dev and /run. A file counts as "text-bearing" by extension (about 60 extensions: docs, office, PDF, markup, code, data). First-match path rules then classify it:
- `.git/`
- site-packages / venv
- node_modules
- `.cargo/registry`, `.rustup`
- build/target/dist
- caches and /tmp
- tooling data: `/mnt/skills`, `~/.claude`, `~/.local/share`
- another agent's downloaded corpus (`/home/user/corpus`)
- system: /usr, /lib, /etc, /opt, /nix/store, /var/lib
- lockfiles
- minified/generated files
- everything else is "user_candidate"

Sources: [scripts/provenance.py](local), [out/provenance.json](local).

| class | files | MB | PDF/Office files |
|---|---|---|---|
| pkg_node | 109,890 | 1,834.9 | 0 |
| system_os (incl. /nix/store) | 80,045 | 939.9 | 4 |
| pkg_python | 63,361 | 776.9 | 4 |
| pkg_rust | 28,932 | 687.1 | 6 |
| other_agent_corpus (third-party code dump) | 12,044 | 266.6 | 11 |
| cache (/tmp, .cache, …) | 2,298 | 143.4 | 92 |
| build_output | 2,317 | 2.8 | 0 |
| app_tooling_data | 929 | 15.7 | 3 |
| **user_candidate** | **276** | **4.2** | 1 |
| total text-bearing | 300,092 | 4,671.5 | — |

- user_candidate is 0.09% of files and 0.09% of bytes. Its top extensions are .rs 209, .md 42, .json 6 and .py 6. Nearly all of it is `/home/user/Filex/{src,docs,research_notes,…}`.
- Before I added the tooling and corpus rules, the "user" class held 13,408 files (4.5%). The rules were refined after inspecting this machine, so the split is tuned to it (circular). On a real machine, rules would also need per-OS app-data locations: `%APPDATA%`, `~/Library`, `AppData\Local`, and so on.
- Literature placeholder for real PCs: Agrawal et al. (FAST'07) found 66–76% of files "locally unwritten", meaning copied or installed. That implies about 25–35% at most are locally authored. The figure is cited in the sibling notes `corpus_census.md` ([fast07 PDF](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)); the background search confirming the paper is at [USENIX FAST'07](https://www.usenix.org/conference/fast-07/five-year-study-file-system-metadata).

### Inferences
- Provenance is the biggest single lever on a developer machine: one or more orders of magnitude. If the 4.67 GB were all text at about 1 char/byte, it would be about 3.2M 400-token chunks (4.67e9 ÷ 1,479). That is about 32 CPU-hours with MiniLM int8 (3.2M × 0.036 s), or 150 CPU-hours with a 12L fp32 model. The sibling census estimated 2.2M 512-token chunks for the same disk. The user part is 4.2 MB, about 2,800 chunks: about 100 CPU-seconds with MiniLM int8.
- For estimates I use a **placeholder** keep-fraction of 25%, with range 10–50%, for a non-developer user's text-bearing files. It is consistent with Agrawal's 24–34% locally-written share, but not measured on a real user disk.

### Gaps
- There is no real user home directory to measure. A walker over real Windows/macOS profiles is needed (the sibling census script supports it).

## End-to-end time and energy estimate (10K / 50K / 300K documents)

### Takeaway
Indexing 300K documents (10 KB of text each, about 6.8 chunks each) with a bge-small-class fp32 model on every chunk costs about **98 CPU-hours**: about 27 h wall on 4 cores, or about 0.5–1 kWh at an assumed 5–10 W/core. Measured and placeholder savings stack as follows:
- int8 quantisation: 2.2×
- provenance filter: 4× (placeholder)
- dedup: 1.18× (placeholder)
- FirstP-style transformer-on-first-chunk with static for the rest: about 5×

Together they bring the same 300K candidates to about **1.8 CPU-hours** (≈30 min wall on 4 cores) with 12L int8, or about **10 minutes** of CPU for static-only. For 10K documents, even the naive baseline is under 1 h wall on 4 cores.

### Cited Findings
Per-document inputs (from the sections above; [scripts/e2e.py](local)):
- Text: 10 KB/doc (**assumption** from the brief), giving 10,000 ÷ 1,479 = **6.76 chunks/doc** of 400 tokens.
- Extraction: 5 ms CPU/doc. This is an **assumption** based on pdfium at about 0.9–1.2 ms/page × 2.4–3.3 pages plus open overhead. It is conservative for Office/text files, which take under 1 ms.
- Tokenization: 0.4 ms/chunk (HF WordPiece, single-thread), so 2.7 ms/doc.
- CDC + hash: about 0.02 ms/doc.
- Non-embedding total: **7.7 ms CPU/doc**.
- Embedding CPU-s/chunk (1-thread, measured): 12L fp32 0.172, 12L int8 0.079, 6L int8 0.036, static 0.00003.
- Wall on 4 cores = CPU-s ÷ (4 × 0.9). The 0.9 is the measured 4-process scaling efficiency (100.6 vs 4 × 28 chunks/s).
- Energy = CPU-s × (5–10 W) ÷ 3.6e6 (**assumed** per-core power, since RAPL is unavailable).

Formula: CPU-s = N_kept × (0.0077 + chunks_embedded/doc × cost_per_chunk) (+ static cost on the remaining chunks for FirstP).

Worked example for 300K, scenario A: 300,000 × (0.0077 + 6.76 × 0.172) = 300,000 × 1.1707 = 351,200 CPU-s = 97.6 CPU-h. Wall on 4 cores is 97.6 ÷ 3.6 = 27.1 h. Energy is 351,200 × 5–10 ÷ 3.6e6 = 0.49–0.98 kWh.

| scenario | 10K: CPU-h / wall-h (4c) / kWh | 50K: CPU-h / wall-h / kWh | 300K: CPU-h / wall-h / kWh |
|---|---|---|---|
| A baseline: 12L fp32, all docs, all chunks | 3.25 / 0.90 / 0.016–0.033 | 16.3 / 4.5 / 0.08–0.16 | 97.6 / 27.1 / 0.49–0.98 |
| A2 alt. baseline: MiniLM-6L int8, all chunks | 0.70 / 0.19 / 0.003–0.007 | 3.49 / 0.97 / 0.017–0.035 | 20.9 / 5.8 / 0.10–0.21 |
| B 12L **int8**, all chunks (measured 2.2×) | 1.51 / 0.42 / 0.008–0.015 | 7.53 / 2.09 / 0.04–0.08 | 45.2 / 12.5 / 0.23–0.45 |
| C = B + provenance keep 25% (placeholder) | 0.38 / 0.10 | 1.88 / 0.52 | 11.3 / 3.1 / 0.06–0.11 |
| D = C + dedup 15% fewer chunks (placeholder) | 0.32 / 0.09 | 1.60 / 0.45 | 9.6 / 2.7 / 0.05–0.10 |
| E = D + FirstP: transformer on chunk 1 only, static on the rest | 0.06 / 0.02 | 0.30 / 0.08 | 1.81 / 0.50 / 0.009–0.018 |
| F = static only on the D set | 0.01 / <0.01 | 0.03 / 0.01 | 0.16 / 0.05 / ~0.001 |

- In F, the CPU time is almost entirely extraction and tokenization (75K docs × 7.7 ms = 578 s). The embedding itself is about 2 s.
- Incremental cost after an edit (measured CDC re-embed fraction): an edited 10 KB doc re-embeds about 1.1–1.25 chunks. With 12L int8 that is about 0.1 s CPU, versus about 0.5 s for a full re-embed of 6.76 chunks with fixed chunking (6 new chunks). For real git-history revisions, CDC re-embeds 31% of chunks per revision, against 66% for fixed chunking.
- Provenance range sensitivity at 300K with scenario D: a keep-fraction of 10% gives 3.9 CPU-h and 50% gives 19.2 CPU-h. This is linear in the keep-fraction.

### Inferences
- The ordering of levers by measured or estimated size:
  1. Provenance (10–1000× on dev machines; about 2–10× placeholder on normal ones).
  2. Not running a transformer on every chunk (FirstP/static-first: about 5×; full static: about 60×).
  3. int8 (2.2×).
  4. Model depth (6L vs 12L: about 2×).
  5. Dedup on initial index (about 1.1–1.3×), with CDC dominating incremental cost (2–5×).
- A background indexer throttled to one core needs CPU-h ≈ wall-h. Under scenario E, a heavy user's 300K docs take about 1.8 h of one core, and a typical 10–50K user takes 4–18 min. Scenario B (12L int8, everything) would occupy one core for 45 h at 300K, which is likely unacceptable on a laptop battery.
- Truncation also has a superlinear benefit inside the transformer. At MiniLM int8, a 128-token window costs 7.8 ms vs 36 ms at 400 tokens. A "first 128–256 tokens per doc" pass is about 5× cheaper again than a 400-token FirstP chunk.

### Gaps
- Energy is unmeasured (no RAPL in the VM). The 5–10 W/core figure is an assumption. Laptop package power also includes uncore and DRAM, and turbo behaviour differs.
- The 10 KB text/doc figure is the brief's assumption, not measured on a user corpus. The sibling census suggests PDF/Office medians vary widely.
- Retrieval quality of FirstP/static-first is not assessed here (sibling "quality" notes).
- I/O cost of reading files from cold disk is not modelled. A cold pdfium pass over the sample corpus took 2.4× the warm time.

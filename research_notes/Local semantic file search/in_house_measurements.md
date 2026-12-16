# In-house measurements: local semantic search building blocks (Linux container, 2026-12-16)

Source for every number below: our own throwaway benchmarks, run once on 2026-12-16 in this session's container. They are not published sources. The scripts are in `/tmp/claude-0/s/345747036881/scratchpad/bench/`, which is temporary and may be wiped:
- `ham/src/main.rs`: Hamming scan + top-k
- `ham/src/bin/rescore.rs`: rescoring and cold-cache scan
- `export.py`: builds the proxy ONNX models
- `bench_embed.py` and `run_embed.sh`: embedding latency, load time and RSS
- `tok_static.py`: tokenizer and static-model timing

**Hardware and software:**
- `lscpu` reports "Intel(R) Xeon(R) Processor @ 2.30GHz", family 6, model 173 (Granite Rapids-class), running under KVM. It has 4 vCPUs (1 thread per core), L1d 48 KiB/core, L2 2 MiB/core, and a reported L3 of 504 MiB (shared host). RAM is 15 GiB. There is one NUMA node.
- Relevant flags: avx2, fma, popcnt, avx512f/bw/vl/dq, **avx512_vpopcntdq**, avx512_bitalg, **avx512_vnni**, **avx_vnni**, avx512_bf16, avx512_fp16, **amx_tile, amx_int8, amx_bf16**.
- Software: rustc/cargo 1.100.1, release build with `RUSTFLAGS="-C target-cpu=native"`. Python 3.13.18, onnxruntime 1.32.0, torch 2.15.0 (PyPI CPU), transformers 5.27.1, fastembed 0.10.0.

**Big caveat on hardware:** this is a shared, virtualized server core. It differs from a typical laptop in three ways:
- **(a)** The 504 MiB L3 means even the 288 MB code arrays can stay cache-resident between "warm" queries. A laptop has 12–36 MB of L3 and will be DRAM-bandwidth-bound much sooner. That is why the LLC-thrashed rows below were added.
- **(b)** AVX-512 VPOPCNTDQ and VNNI/AMX make popcount and int8 GEMM unusually fast. Apple M-series (NEON) and older or consumer x86 parts without AVX-512 will be slower, especially for int8 transformer inference.
- **(c)** Noisy neighbours cause the p95 spikes. Treat these numbers as indicative of a mid-range-to-good x86 server core, not as laptop numbers.

## Q1. Brute-force Hamming scan and rescoring latency

### Takeaway
A flat scan with u64 XOR+popcount covers 700k × 384-bit codes in about 2 ms on one thread and about 0.7–1 ms on 4 threads. 3M × 768-bit codes take about 21–27 ms on one thread and 8–10 ms on 4 threads (27 ms on 1 thread with a cold LLC).
- Top-2000 selection adds little when done with a counting histogram (Hamming distances are small integers). A binary heap is 20–80% slower.
- int8 rescoring of 2,000 random-access 384-d candidates costs about 0.5–0.7 ms.
- Brute force is therefore "instant" (well under 16 ms) up to roughly 2–3M items with 4 threads on this machine.

### Cited Findings
Method:
- Random codes come from an xorshift generator, stored contiguously as `[u64; W]` per item, with W a compile-time const.
- The scan writes a u16 distance per item.
- "topk" is a 2-pass counting/histogram threshold selection for k=2000 over the distance buffer.
- "heap1" is a fused scan with a bounded `BinaryHeap` of k=2000.
- 4 threads use `std::thread::scope` over contiguous chunks; the measured time includes thread spawn. Per-thread top-k results are merged with `select_nth_unstable`.
- Each mode was run 30 times after 3 warm-up runs, with a new random query each time.
- GB/s = code-array bytes / median time.
- Source: own measurement (`ham/src/main.rs`).

| mode | n × bits | reps | array | median ms | p95 ms | min ms | GB/s (median) |
|---|---|---|---|---|---|---|---|
| scan, 1 thread | 700k × 384 | 30 | 34 MB | 1.92 | 2.71 | 1.46 | 17.5 |
| scan + top-2000, 1 thread | 700k × 384 | 30 | 34 MB | 2.05 | 2.09 | 1.98 | 16.4 |
| fused heap top-2000, 1 thread | 700k × 384 | 30 | 34 MB | 2.45 | 3.19 | 2.38 | 13.7 |
| scan, 4 threads | 700k × 384 | 30 | 34 MB | 0.70 | 1.19 | 0.56 | 47.7 |
| scan + top-2000, 4 threads | 700k × 384 | 30 | 34 MB | 0.96 | 1.80 | 0.73 | 35.0 |
| scan, 1 thread | 2M × 384 | 30 | 96 MB | 10.20 | 11.90 | 9.59 | 9.4 |
| scan + top-2000, 1 thread | 2M × 384 | 30 | 96 MB | 11.48 | 12.17 | 10.81 | 8.4 |
| fused heap top-2000, 1 thread | 2M × 384 | 30 | 96 MB | 13.59 | 14.36 | 12.33 | 7.1 |
| scan, 4 threads | 2M × 384 | 30 | 96 MB | 2.41 | 2.51 | 2.26 | 39.8 |
| scan + top-2000, 4 threads | 2M × 384 | 30 | 96 MB | 2.51 | 3.54 | 2.20 | 38.3 |
| scan, 1 thread | 3M × 512 | 30 | 192 MB | 15.74 | 16.13 | 15.22 | 12.2 |
| scan + top-2000, 1 thread | 3M × 512 | 30 | 192 MB | 18.20 | 18.69 | 17.67 | 10.5 |
| fused heap top-2000, 1 thread | 3M × 512 | 30 | 192 MB | 25.39 | 26.08 | 24.74 | 7.6 |
| scan, 4 threads | 3M × 512 | 30 | 192 MB | 4.53 | 5.07 | 4.24 | 42.4 |
| scan + top-2000, 4 threads | 3M × 512 | 30 | 192 MB | 5.35 | 8.29 | 5.05 | 35.9 |
| scan, 1 thread | 3M × 768 | 30 | 288 MB | 21.05 | 26.01 | 19.97 | 13.7 |
| scan + top-2000, 1 thread | 3M × 768 | 30 | 288 MB | 27.26 | 29.95 | 21.01 | 10.6 |
| fused heap top-2000, 1 thread | 3M × 768 | 30 | 288 MB | 38.84 | 42.81 | 33.62 | 7.4 |
| scan, 4 threads | 3M × 768 | 30 | 288 MB | 8.07 | 10.88 | 6.73 | 35.7 |
| scan + top-2000, 4 threads | 3M × 768 | 30 | 288 MB | 9.20 | 11.86 | 7.60 | 31.3 |

Cold-cache variants:
- A 2 GiB buffer is written at 64 B stride before each query, which evicts the 504 MiB LLC.
- The kernel here is a generic slice loop (runtime W, not const-generic), so it is somewhat slower than the table above even when warm.
- 15 repetitions each.
- Source: own measurement (`ham/src/bin/rescore.rs`).

| case | reps | median ms | p95 ms | GB/s |
|---|---|---|---|---|
| cold scan 700k × 384, 1 thread | 15 | 5.31 | 12.93 | 6.3 |
| cold scan 700k × 384, 4 threads | 15 | 2.73 | 6.76 | 12.3 |
| cold scan 3M × 768, 1 thread | 15 | 27.04 | 33.34 | 10.7 |
| cold scan 3M × 768, 4 threads | 15 | 10.36 | 18.25 | 27.8 |

Rescoring:
- 2,000 random candidate ids out of 700k, sorted ascending before the gather.
- Each candidate gets a 384-d dot product, then the top 20 are selected.
- The int8 array is 269 MB and the fp32 array is 1.07 GB. "Thrashed" means the 2 GiB eviction pass ran before each query.
- 50 repetitions.
- Source: own measurement (`ham/src/bin/rescore.rs`).

| case | reps | median ms | p95 ms |
|---|---|---|---|
| int8 dot 2000 × 384, warm-ish | 50 | 0.490 | 0.556 |
| int8 dot 2000 × 384, LLC thrashed | 50 | 0.680 | 0.931 |
| fp32 dot 2000 × 384, warm-ish | 50 | 0.632 | 0.729 |
| fp32 dot 2000 × 384, LLC thrashed | 50 | 0.678 | 0.803 |

### Inferences
- **Single thread:** with codes resident in cache, it reaches 10–17 GB/s, which is compute-bound on popcount. Cold, it drops to 6–11 GB/s. A laptop with dual-channel DDR5 (very roughly 50–100 GB/s peak, about 15–25 GB/s achievable on one core) should be in the same order of magnitude on one core. 4 threads will be capped by DRAM bandwidth, not by cores. This is an estimate, not measured here.
- **Latency budget for "near-instant" (<16 ms frame) with 4 threads:**
  - 700k × 384: about 1 ms.
  - 2M × 384: about 2.5 ms.
  - 3M × 512: about 5 ms.
  - 3M × 768: about 9–10 ms warm and about 10 ms median / 18 ms p95 cold.
  - On one thread, 3M × 768 (21–27 ms) misses a 16 ms frame.
- **Choice of selection method:** use histogram/counting selection for Hamming top-k, not a heap. The heap cost 20–80% more at k=2000.
- **Rescoring cost:** rescoring 2,000 candidates is cheap (<1 ms) even with random access into an array that does not fit in LLC. int8 and fp32 cost about the same here, because the gather (memory latency) dominates. int8's advantage is mainly storage: 269 MB vs 1.07 GB at 700k × 384.
- **Superlinear 4-thread speedup:** the 2M × 384 case sped up 4.2× on 4 threads. This is probably because the 1-thread run was not fully cache-resident (9.4 GB/s vs 17.5 GB/s at 700k), while the 4-thread chunks were. It is cache-effect noise, not a real >4× speedup.
- **Per-query thread spawn:** spawning threads per query (scoped threads) is included in the 4-thread numbers and was cheap enough. A persistent pool would shave a little more.

### Gaps
- Not measured: an explicit AVX-512 VPOPCNTDQ intrinsic kernel. The `target-cpu=native` auto-vectorisation was not inspected in assembly.
- No measurement on an ARM/Apple laptop or a consumer x86 without AVX-512.
- No mmap'd-from-disk (page-cache-cold) scan. All arrays were in RAM.
- Random codes do not reflect the distance distribution of real embeddings. The histogram threshold behaves the same, but the number of ties at the cutoff differs.

## Q2. Single-query embedding latency (CPU, batch 1)

### Takeaway
**No real embedding model weights could be downloaded.** Every number below comes from **same-architecture proxies with random weights**. They measure latency, load time and memory only, and say nothing about quality.

On this CPU (which has VNNI/AMX), the 6-layer 384-hidden model (shape of all-MiniLM-L6-v2 / arctic-embed-xs) embeds a 12-token query in:
- int8: about 1.5 ms (1 thread), about 1.2 ms (4 threads)
- fp32: about 2.5–3 ms (1 thread), about 1.35 ms (4 threads)

The 12-layer models (shape of bge-small-en-v1.5 / multilingual-e5-small) take:
- int8: about 2.4–2.8 ms (1 thread), about 2.0 ms (4 threads)
- fp32: about 9–10 ms (1 thread), about 2.5–3 ms (4 threads)

### Cited Findings
Download attempts. Source: own attempts in this session.
- **Blocked by proxy:** `fastembed` 0.10.0 `TextEmbedding(...)` for `BAAI/bge-small-en-v1.5`, `sentence-transformers/all-MiniLM-L6-v2` and `snowflake/snowflake-arctic-embed-xs` failed. The error was "Could not download model from HuggingFace: 403 Forbidden (agent proxy: no rule or network setting allows this host)", and fastembed lists no alternative URL source for these models in 0.10.0 (`sources.url = None`).
- **Unsupported in fastembed:** `intfloat/multilingual-e5-small` is not supported by fastembed 0.10.0 `TextEmbedding`.
- **Legacy GCS bucket:** the old tarballs `https://storage.googleapis.com/qdrant-fastembed/fast-{bge-small-en-v1.5,all-MiniLM-L6-v2,multilingual-e5-small,bge-small-en}.tar.gz` all returned HTTP 403 `AccessDenied` ("Anonymous caller does not have storage.objects.get access").
- **model2vec/potion:** these weights are also hosted on huggingface.co, so they were not reachable. Only a shape proxy was timed.
- **PyTorch CPU index:** download.pytorch.org was blocked, but the PyPI `torch` wheel installed fine.

How the proxies were built:
- `transformers.BertModel` with random init (seed 0) was exported with `torch.onnx.export` (opset 17, dynamic batch and sequence axes).
- The export was then fused with `onnxruntime.transformers.optimizer.optimize_model(model_type="bert")`, which gives the "fp32" model.
- `onnxruntime.quantization.quantize_dynamic(weight_type=QInt8)` then gives the "int8" model, which uses dynamic activation quantization.
- Parameter counts match the real models: 22.71M (L6-H384, vocab 30,522), 33.36M (L12-H384, vocab 30,522) and 117.65M (L12-H384, vocab 250,037).
- File sizes:
  - L6: fp32 90.2 MB, int8 22.6 MB
  - L12 / 30k vocab: fp32 132.7 MB, int8 33.3 MB
  - L12 / 250k vocab: fp32 469.9 MB, int8 117.6 MB
- Source: own measurement (`export.py`).

How latency was measured:
- onnxruntime 1.32.0 CPUExecutionProvider, `intra_op_num_threads` = 1 or 4, `inter_op_num_threads` = 1, ORT_ENABLE_ALL.
- Input: batch 1, sequence length 12 (a 3–8 word query plus [CLS]/[SEP] is typically about 8–14 WordPiece tokens) or 32.
- Each timed call is one `session.run` plus mean pooling and L2 normalisation in numpy. Tokenization is excluded and measured separately.
- 20 warm-up calls, then 300 timed calls.
- Source: own measurement (`bench_embed.py`).

| proxy (shape of) | precision | threads | seq | median ms | p95 ms | min ms |
|---|---|---|---|---|---|---|
| L6-H384, 30k vocab (all-MiniLM-L6-v2, arctic-embed-xs) | fp32 | 1 | 12 | 3.02 (repeats: 2.48 / 2.69 / 3.14) | 3.44 | 2.75 |
| | fp32 | 1 | 32 | 9.37 | 10.64 | 6.71 |
| | fp32 | 4 | 12 | 1.35 | 1.63 | 1.19 |
| | fp32 | 4 | 32 | 2.58 | 3.34 | 2.35 |
| | int8 | 1 | 12 | 1.47 | 1.60 | 1.36 |
| | int8 | 1 | 32 | 2.80 | 3.23 | 2.34 |
| | int8 | 4 | 12 | 1.21 | 1.59 | 1.05 |
| | int8 | 4 | 32 | 1.78 | 2.34 | 1.59 |
| L12-H384, 30k vocab (bge-small-en-v1.5) | fp32 | 1 | 12 | 10.34 (repeats: 10.06 / 10.37 / 10.92) | 12.12 | 9.06 |
| | fp32 | 1 | 32 | 19.27 | 22.05 | 16.86 |
| | fp32 | 4 | 12 | 2.51 | 3.19 | 2.24 |
| | fp32 | 4 | 32 | 5.39 | 7.52 | 4.86 |
| | int8 | 1 | 12 | 2.41 (repeats: 2.71 / 2.74 / 2.86) | 2.85 | 2.25 |
| | int8 | 1 | 32 | 5.27 | 6.15 | 4.59 |
| | int8 | 4 | 12 | 2.03 | 2.85 | 1.69 |
| | int8 | 4 | 32 | 3.41 | 4.10 | 3.09 |
| L12-H384, 250k vocab (multilingual-e5-small) | fp32 | 1 | 12 | 9.15 | 12.81 | 5.70 |
| | fp32 | 1 | 32 | 19.11 | 23.45 | 16.81 |
| | fp32 | 4 | 12 | 3.06 | 4.00 | 2.38 |
| | fp32 | 4 | 32 | 5.82 | 8.24 | 4.96 |
| | int8 | 1 | 12 | 2.79 | 3.07 | 2.30 |
| | int8 | 1 | 32 | 5.26 | 5.52 | 5.09 |
| | int8 | 4 | 12 | 1.99 | 2.32 | 1.75 |
| | int8 | 4 | 32 | 3.63 | 4.51 | 2.99 |

Tokenizer and static-model costs. Source: own measurement (`tok_static.py`).
- **Tokenization:** a HF `tokenizers` WordPiece tokenizer (BERT normalizer and pre-tokenizer, trained on synthetic text, vocab target 30,522) encodes one short query in **12.5 µs median, 21.8 µs p95** (5,000 calls, called from Python). This is negligible next to the model.
- **Static model:** the potion-base-8M shape proxy (random table of 29,528 × 256 fp32) does tokenize, gather and mean-pool in **24.2 µs median, 43.3 µs p95** (5,000 calls, numpy).

### Inferences
- **int8 vs fp32:**
  - int8 dynamic quantization roughly halves the 6-layer model's single-thread latency.
  - It cuts the 12-layer model's single-thread latency about 4×. That ratio reflects VNNI/AMX on this CPU and will be smaller on CPUs without int8 dot-product instructions.
  - At 4 threads, int8 and fp32 converge for short queries, because fixed per-op overhead dominates at seq=12.
- **"Feels instant" on this class of CPU:** any of these small models embeds a query in under about 3 ms with int8, or with fp32 on 4 threads. Query embedding is not the bottleneck; scan + rescore + UI is comparable or larger.
  - On a laptop without AVX-512/VNNI, expect a multiple of these numbers. Published figures in sibling notes should be used for that. This is an inference, not measured.
- **Anomaly:** 12-layer fp32 on 1 thread (about 10 ms) is about 3.4× the 6-layer fp32 (about 3 ms), not the expected 2×. It reproduced in 3 repeats. The cause was not investigated; candidates are fusion or kernel differences and cache effects. Treat single-thread fp32 numbers as noisy.
- **Vocabulary size:** a 250k vocabulary barely affects latency (the embedding lookup is a gather). It mainly affects size, load time and RSS (Q3).
- **Static models:** model2vec-style static embeddings cost tens of microseconds per query. Their quality on filenames is unknown here.

### Gaps
- **No real weights:** there is no measurement on real weights. A random-weight network has the same FLOPs and shapes but may differ slightly in quantization behaviour and in the token counts real tokenizers produce. Tokenizer-to-token-count for real vocabularies was not measured.
- **Rust runtime not measured:** the `ort` crate and candle were not measured. Python call overhead is included in the numbers (probably tens of µs).
- **Embedding quality:** quality was not measured for any model (see Q4).

## Q3. Model load time (cold process start to first embedding) and RSS

### Takeaway
For the proxies, the time from process spawn to the first embedding was:
- About 135–180 ms (int8) and 200–330 ms (fp32) for the 30k-vocab models
- About 250–310 ms (int8) and 0.8–1.1 s (fp32) for the 250k-vocab 12-layer model

Of this, about 80–90 ms is Python + numpy + onnxruntime import. Peak RSS ranged from 87 MB (L6 int8) to 868 MB (L12 / 250k fp32), against a 45 MB baseline.

### Cited Findings
How it was measured:
- `cold_to_first` is the wall clock from the parent shell (`date +%s.%N`) just before spawning `python -I bench_embed.py` until the first embedding returns.
- `import` is spawn to "imports done". `session` is `InferenceSession` construction, including graph optimisation.
- RSS is `ru_maxrss` measured after the first embedding and after 320 runs.
- The page cache was dropped once (`echo 3 > /proc/sys/vm/drop_caches`) before the sweep. That only makes the first run (558 ms) truly disk-cold; later runs read model files from the page cache.
- Baseline RSS for Python + numpy + onnxruntime with no model loaded: 44.7 MB.
- Source: own measurement (`bench_embed.py`, `run_embed.sh`).

| proxy | precision | session create ms (range over 4–7 runs) | spawn→first embedding ms (range) | RSS after first embedding MB | peak RSS MB |
|---|---|---|---|---|---|
| L6-H384 / 30k | fp32 | 113–159 | 201–266 (the first, disk-cold run of the whole sweep: 558) | 183–184 | 184 |
| L6-H384 / 30k | int8 | 40–67 | 135–165 | 87–89 | 90 |
| L12-H384 / 30k | fp32 | 178–221 | 277–329 | 225 | 225 |
| L12-H384 / 30k | int8 | 54–87 | 144–221 | 99–101 | 102 |
| L12-H384 / 250k | fp32 | 711–977 | 813–1084 | 868–869 | 869 |
| L12-H384 / 250k | int8 | 165–208 | 256–314 | 258–259 | 259 |

### Inferences
- **Load time:** loading an int8 small model is a 50–200 ms one-time cost on top of process start. A resident daemon or lazily-warmed session hides it entirely. A per-query cold load would not feel instant, especially for fp32 multilingual (about 1 s).
- **RSS:** RSS roughly equals the model file size plus about 45–60 MB of runtime. The int8 English small models (about 90–100 MB total RSS) are the realistic choice for an always-resident daemon. The 250k-vocab multilingual fp32 (about 870 MB) is not.
- **Rust host:** a Rust host using `ort` would drop the about 80 ms Python import and part of the baseline RSS. This is an inference; it was not measured.

### Gaps
- The disk-cold load was captured only once (558 ms for L6 fp32, Python import cold as well). Model files were page-cached for every other run.
- The Rust `ort` crate's load time and RSS were not measured.

## Q4. Binary-quantization recall sanity check on filenames

### Takeaway
**Not performed.** It requires a real embedding model, and none could be downloaded (Q2). Running it on random-weight proxies would produce meaningless recall numbers, so it was deliberately skipped rather than faked.

### Cited Findings
- No real model loaded. Sources: huggingface.co was blocked by the agent proxy (403), and the legacy storage.googleapis.com qdrant-fastembed bucket returned AccessDenied (403). Source: own attempts in this session.

### Inferences
- The latency half of the pipeline (Q1) is established. Whether binary(top-2000) plus int8/float rescoring preserves recall@10 for short filename-like texts is still open.

### Gaps
- Recall@10 for binary-then-rescore vs exact float on filenames is unmeasured. To close it, rerun in an environment that can reach huggingface.co, or with locally supplied ONNX weights. The plan:
  - Generate about 20k synthetic filenames and 50 NL queries with defined targets.
  - Embed them with bge-small-en-v1.5 or all-MiniLM-L6-v2.
  - Compare exact cosine top-10 with Hamming top-2000 followed by float rescoring.

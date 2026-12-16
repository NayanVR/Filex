# Embedding quantization (binary/int8) and brute-force vs ANN search at desktop scale (0.5M–5M vectors, CPU)

Research date: 2026-12-16. Method note: in this session, direct page fetches to huggingface.co, qdrant.tech and elastic.co were blocked by the sandbox network policy. Only github.com fetched directly. Figures from those three sites therefore come from (a) GitHub mirrors of the vendor articles where available, or (b) search-engine snippets of the primary page. Snippet-sourced figures are labelled "(snippet)" and should be re-checked against the primary page before they are quoted as final. "Derived" means my arithmetic, which is shown.

Design under test: 1-bit BQ embeddings (384 dims -> 48 B), brute-force Hamming scan of ~700k vectors (~34 MB), int8/float rescoring of the top 1–2k candidates, no HNSW.

## 1. Binary quantization recall/quality retention

### Takeaway
BQ plus rescoring keeps roughly 92–99% of float quality on models that suit it. The gain is largest at high dimensions (1024–3072). Without rescoring, binary-only quality ranges from good to poor, and 384–512-dim models sit at the weak end. Some models (e5-base-v2, nomic v1.5) lose a lot even with rescoring, so the model choice decides whether BQ works. This has to be measured on the chosen model before the design is committed.

### Cited Findings
- HF/mixedbread "Embedding Quantization" study (Mar 2024): mxbai-embed-large-v1 (1024-d) keeps 92.53% of retrieval NDCG@10 with binary only and 96.45% with binary search plus float32-query rescoring. Storage drops 32x, and retrieval is "up to 45x faster" (snippet) — [HF blog](https://huggingface.co/blog/embedding-quantization); [Philipp Schmid launch post](https://x.com/_philschmid/status/1771205740562125160); [secondary summary](https://dev.to/m_t_ramkrushna/your-vector-index-is-32x-bigger-than-it-needs-to-be-embedding-quantization-with-rescoring-monday-2n67)
- Same study, per-model retention with binary plus rescoring (secondary summary attributing figures to the HF blog; table not verified directly): mxbai-embed-large-v1 96.45%, Cohere embed-english-v3.0 94.6%, **all-MiniLM-L6-v2 (384-d) 93.79%**, nomic-embed-text-v1.5 87.7%, **e5-base-v2 (768-d) 74.77%** — [summary](https://dev.to/m_t_ramkrushna/your-vector-index-is-32x-bigger-than-it-needs-to-be-embedding-quantization-with-rescoring-monday-2n67), citing [HF blog](https://huggingface.co/blog/embedding-quantization)
- sentence-transformers README (primary, GitHub): "up to ~96%" retention with binary plus float32 rescoring. Rescoring retrieves `rescore_multiplier * top_k` binary candidates. A 41M-text Wikipedia demo uses a binary index of 5.2 GB in RAM, with int8 vectors (47.5 GB) left on disk and loaded on demand. It takes the binary top-40 and keeps the top-10 after int8 rescoring. Float32 for 50M x 1024-d would be ~200 GB — [sentence-transformers README](https://github.com/huggingface/sentence-transformers/blob/main/examples/sentence_transformer/applications/embedding-quantization/README.md)
- Qdrant (article dated 2024-02-21, now retired into the docs) recall with rescoring at 3x oversampling, DBpedia/OpenAI: text-embedding-3-large 3072-d **0.9966**, 3-large truncated to 1536-d **0.9826**, 3-small 1536-d **0.9847**. Without rescoring, 3-large 3072-d gets ~76–77%. **3-small at 512-d gets ~53–55% without rescoring and 71–91% with rescoring**, and higher oversampling gives diminishing returns at low dims. Guidance: "Use the highest dimension available", oversampling 3 — [Qdrant landing_page article on GitHub](https://github.com/qdrant/landing_page/blob/master/qdrant-landing/content/articles/binary-quantization-openai.md)
- Qdrant docs: ada-002 ~0.98 recall@100 at 4x oversampling with rescoring. Rescoring is on by default for BQ (snippet) — [Qdrant quantization docs](https://qdrant.tech/documentation/manage-data/quantization/)
- Qdrant "When your collection outgrows RAM": 1-bit without rescoring recalled **0.605** of exact results. With oversampling plus rescoring it reached **0.988** at 1/32 the size. Going from 2x to 4x oversampling added little (snippet) — [Qdrant docs](https://qdrant.tech/documentation/search-tuning/when-your-collection-outgrows-ram/). A third-party run measured 0.672 without rescoring — [Medium](https://medium.com/@mohammedarbinsibi/16-smaller-vectors-in-qdrant-memory-recall-and-latency-results-6081bda5092f)
- Elastic BBQ (RaBitQ-style, one bit per dim plus corrective factors) on **e5-small (384-d)**: ~74% recall at one bit before reranking. Elastic also says that "since the number of dimensions are fewer, the BBQ distance calculation isn't that much faster than our optimized int4" (snippet) — [Elastic BBQ blog](https://www.elastic.co/search-labs/blog/better-binary-quantization-lucene-elasticsearch). ES 8.18 added "optimized scalar quantization" to BBQ, with recall gains up to ~20% in extreme cases (snippet) — [Elastic OSQ blog](https://www.elastic.co/search-labs/blog/optimized-scalar-quantization-elasticsearch)
- Elastic BBQ vs PQ on E5-small, 500k vectors: PQ took ~56x longer to quantize and searched ~2x slower (meetup write-up, secondary) — [lucaberton.com](https://lucaberton.com/blog/elastic-meetup-elasticon-amsterdam-2024-bbq-vector-search/)
- Meilisearch arroy, 3072-d with BQ: Recall@20 fell from **0.82 to 0.70** (no rescoring). Meilisearch's own comparison post says BQ "has the downside of highly reducing the relevancy" (snippet) — [Kerollmops blog: 7x faster with BQ](https://blog.kerollmops.com/meilisearch-indexes-embeddings-7x-faster-with-binary-quantization); [Meilisearch vs Qdrant issue](https://github.com/Kerollmops/blog/issues/18)
- mixedbread's earlier "binary MRL" post says int8 retention was not evaluated there — [mixedbread binary-MRL blog](https://www.mixedbread.com/blog/binary-mrl)

### Inferences
- For a 384-d model, plan around ~0.55–0.75 binary-only recall (Qdrant 512-d ~53–55%; Elastic e5-small 384-d ~74%). Rescoring a large candidate pool is therefore the core of the design, not an option.
- A 1–2k candidate pool for top-10/top-50 is an oversampling factor of 20–200x, well above the 3–4x vendor default. That is probably what rescues a 384-d model. Low-dim results show diminishing returns per oversampling step, not a ceiling at 3x, so recall near ~0.95+ with 1–2k candidates is plausible but unmeasured. It must be benchmarked on the actual model and corpus.
- all-MiniLM-L6-v2 (93.79%) shows small 384-d models are not automatically bad. e5-base-v2 (768-d, 74.77%) shows a model can be bad at any dim. Compatibility depends on the model more than on dimension alone, which argues for a quantization-aware model (mxbai, Cohere v3, or any model trained with a binary/MRL loss).
- On 384-d specifically, Elastic's remark that 1-bit is "not much faster than int4" weakens the speed case for binary over int4 at this size. Binary still wins on memory (48 B vs 192 B).

### Gaps
- Could not read the HF blog's per-model tables directly (huggingface.co blocked). The per-model figures above come from one secondary summary.
- No published numbers found for bge-small-en-v1.5 under BQ. Elastic's BBQ oversampling sweep for e5-small (1x–5x) was seen only as a snippet with no recall values.
- No published measurement of recall vs a 1–2k fixed rescoring pool (as opposed to 3–5x multipliers) for 384-d models.
- RaBitQ arXiv numbers (error bounds, recall vs bits) were not retrieved in this session.

## 2. int8 / scalar, 4-bit, and PQ retention

### Takeaway
Int8 is close to lossless: ~97% retention raw and ~99%+ when rescored with float, at 4x compression. It is the standard rescoring tier. 4-bit and PQ sit between int8 and binary, and PQ has high build/training cost.

### Cited Findings
- HF/mixedbread: int8 retains **99.3%** with rescoring, at 4x less memory and up to 4x faster retrieval (snippet of launch post) — [Philipp Schmid](https://x.com/_philschmid/status/1771205740562125160). Another summary reports ~97% raw int8 and ~99% rescored — [dev.to summary](https://dev.to/m_t_ramkrushna/your-vector-index-is-32x-bigger-than-it-needs-to-be-embedding-quantization-with-rescoring-monday-2n67)
- The int8 vectors in the 41M demo were kept on disk (47.5 GB) and read only for the rescore set — [sentence-transformers README](https://github.com/huggingface/sentence-transformers/blob/main/examples/sentence_transformer/applications/embedding-quantization/README.md)
- Elastic: at 384-d, optimized int4 is about as fast as BBQ 1-bit (snippet) — [Elastic BBQ blog](https://www.elastic.co/search-labs/blog/better-binary-quantization-lucene-elasticsearch)
- PQ took 56x longer to build than BBQ and searched 2x slower (E5-small, 500k) — [lucaberton.com](https://lucaberton.com/blog/elastic-meetup-elasticon-amsterdam-2024-bbq-vector-search/)

### Inferences
- An int8 rescoring tier for 700k x 384 is 700k x 384 B = 269 MB (derived). For 2k candidates per query it reads 2,000 x 384 B = 768 KB of random accesses, which is negligible from an mmapped file in page cache. A float32 tier is 1.08 GB for 700k (derived) and buys only ~0.3–1 point over int8, so int8 is the better rescoring tier.

### Gaps
- No authoritative 4-bit retention table found for small models. PQ recall numbers at 384-d not found.

## 3. Hamming/popcount scan throughput and derived latencies

### Takeaway
Measured exact binary scans run at ~0.4–0.7 ms per query for ~1M x 256-bit on a modern server core (VSAG/FAISS on Zen 5). On a weak cloud Xeon, faiss's single-threaded IndexBinaryFlat achieves ~6–13 GB/s effective. The scan is memory-bandwidth bound once the codes exceed cache. For 700k x 384-bit (33.6 MB) the expected single-query latency is ~0.7–5 ms on one core, and lower with multithreading. "A few ms" is credible. faiss's IndexBinaryFlat is single-threaded for nq=1 before a fix proposed in Oct 2026, so a custom scan should split the database across threads itself.

### Cited Findings (measured, with hardware)
- VSAG PR #3291 (AMD EPYC 9A75, Zen 5): VPOPCNTDQ kernel computes a 256-bit distance in **0.19 ns** and reads **~170 GB/s from cache**, 15–44x faster than the generic kernel. Exact search, **sift-256-hamming 988,258 x 256-bit: brute_force 1,533 QPS vs faiss IndexBinaryFlat 1,491 QPS**. word2bits-800 (399k x 800-bit): 1,134 vs 979 QPS. The graph index (hgraph) on sift-256-hamming reaches 0.9914 recall@10 at 15.9k QPS (ef=40) and 0.9977 at 9.3k QPS (ef=80). Thread count and date not stated — [VSAG PR #3291](https://github.com/antgroup/vsag/pull/3291)
- faiss issue #5700 (opened 2026-10-03; Kaggle 4 vCPU Intel Xeon 2.2 GHz, ~2 physical cores; faiss 1.15.1; k=10): **1M x 1024-bit, nq=1, 1 thread: 20.36 ms**. With 4 threads the original code is *slower* (27.36 ms), because the OpenMP loop runs over queries only. The patched version scales to 22.3 / 11.0 / 8.72 ms at 1/2/4 threads. **99,936 all-MiniLM-L6-v2 vectors sign-binarized to 384 bits, nq=1: 0.747 ms -> 0.370 ms with the patch** — [faiss #5700](https://github.com/facebookresearch/faiss/issues/5700)
- rust crate hamming-bitwise-fast's comparison on AMD EPYC 9845 (AVX-512 VPOPCNTDQ): SimSIMD ~3.2 ns per 64-byte pair vs ~48 ns for a naive function (runtime CPUID dispatch picks VPOPCNTDQ) (snippet) — [lib.rs hamming-bitwise-fast](https://lib.rs/crates/hamming-bitwise-fast)
- SimSIMD supports u1 Hamming/Jaccard on serial, AVX-512 VPOPCNTDQ, NEON and SVE paths. Its README did not show a binary-specific throughput table in what I could retrieve — [SimSIMD fork README](https://github.com/Nuzhny007/simsimd)
- TopK reports a NEON 1024-bit Hamming kernel sustaining "nearly 350 GB/s". The chip and thread count were not visible in the snippet, so the figure is likely multi-core and cache-resident. Treat it as a vendor claim — [TopK blog](https://www.topk.io/blog/binary-vector-search-arm-neon)
- Luxir PR: binary Hamming scorer, ~0.29 ms per query on an i7 microbenchmark (dataset size not visible in snippet) — [Luxir PR #345](https://github.com/luxir-search/luxir/pull/345)

### Derived latencies (transparent arithmetic)
Effective scan bandwidths implied by the measurements above:
- faiss old, 1 thread, weak Xeon: 1M x 128 B = 128 MB / 20.36 ms ≈ **6.3 GB/s**. 384-bit case: 99,936 x 48 B = 4.8 MB / 0.747 ms ≈ 6.4 GB/s, and 4.8 MB / 0.370 ms ≈ **13 GB/s** patched.
- faiss patched, 4 threads: 128 MB / 8.72 ms ≈ **14.7 GB/s** (2 physical cores).
- VSAG Zen 5: 988,258 x 32 B = 31.6 MB / (1/1,533 s = 0.652 ms) ≈ **48 GB/s** effective (thread count not stated).

| Workload | Size | @6.3 GB/s (1 weak core) | @13–15 GB/s | @48 GB/s (Zen 5) |
|---|---|---|---|---|
| 700k x 384-bit (48 B) | 33.6 MB | 5.3 ms | 2.2–2.6 ms | 0.70 ms |
| 2M x 384-bit | 96 MB | 15.2 ms | 6.4–7.4 ms | 2.0 ms |
| 3M x 512-bit (64 B) | 192 MB | 30.5 ms | 12.8–14.8 ms | 4.0 ms |
| 3M x 768-bit (96 B) | 288 MB | 45.7 ms | 19–22 ms | 6.0 ms |
| 5M x 384-bit | 240 MB | 38 ms | 16–18 ms | 5.0 ms |

Compute-bound floor (VSAG 0.19 ns per 256 bits, so ~0.29 ns per 384 bits): 700k x 0.29 ns ≈ **0.2 ms** if the data were in cache. 34 MB exceeds the L2 of every laptop and the L3 of most, so the real limit is DRAM/LLC bandwidth, not popcount.

Rescore of 2k int8 x 384 candidates: 2,000 x 384 multiply-adds = 0.77M MACs, in the tens of microseconds with SIMD (derived, no measurement found). The top-k selection over 700k scores with a small heap or a counting/histogram over Hamming distances 0..384 is O(N) and cheap. faiss has a "counting" path for this.

### Inferences
- A 700k x 48 B scan fits the "few ms" target with margin on any recent laptop. Splitting it across 4–8 threads should bring it to ~1 ms. At 2–5M vectors the single-threaded scan reaches 15–40 ms on weak hardware, which is no longer "instant" per keystroke without threads, early termination or a coarse prefilter.
- Laptop DRAM bandwidth (single-core reachable often ~15–30 GB/s on x86, higher on Apple M-series) is the binding constraint. The weak cloud Xeon numbers are a realistic floor. Battery-saver/E-cores could look like the 6 GB/s column.
- The 34 MB hot set competes with the existing filename index for page cache and RAM. Keeping it resident (mlock or prefault) avoids first-query page-fault latency after idle, which would otherwise dominate.

### Gaps
- No primary SimSIMD/NumKong binary GB/s table, no direct Apple M1–M4 Hamming-scan measurement, and no measured laptop DRAM bandwidth figures were retrievable (Lemire's blog and SimSIMD's benchmarks were not reached). The laptop bandwidth range above is my estimate, not a cited figure.
- The mixedbread 41M Wikipedia demo latency figure was not retrieved.

## 4. HNSW / IVF / DiskANN costs at 1M–5M vectors, and deletion behaviour

### Takeaway
HNSW gives sub-ms queries but adds ~128–200+ B per vector of graph links (more than the 48 B binary code itself). Build takes minutes to hours. Deletes are tombstones whose quality degrades under churn. For a file index with constant churn, the brute-force binary design avoids the hardest operational problem: graph maintenance under updates.

### Cited Findings
- HNSW memory ≈ d x 4 B + ~8 x M B per vector for layer-0 edges, plus a small upper-layer overhead. An hnswlib estimate puts 1M x 128-d at M=16 at ~640–670 MB (blog estimate, not measured) — [arc-labs HNSW tuning](https://arc-labs.ai/learn/hnsw-tuning); [zeroentropy HNSW](https://www.zeroentropy.dev/concepts/hnsw/)
- Going from M=16 to M=32 needed 18.39x more build time on Gist for a recall-satisfying configuration (arXiv paper, snippet) — [ANN Search: Recall What Matters](https://arxiv.org/pdf/2606.04522)
- Deletes: hnswlib `mark_deleted` keeps the node in the graph for routing and filters it out of results. `allow_replace_deleted` lets new items reuse slots. The "replaced_update" strategy creates **unreachable points** (no in-edges) that accumulate with churn. The MN-RU variant slows but does not remove this — [arXiv 2407.07871](https://arxiv.org/pdf/2407.07871)
- Practitioner reports: "after enough churn, recall degrades and the index needs rebuilding". Searches that drop tombstoned candidates return fewer live results than ef implies. One small synthetic test lost ~1.9 pts recall at 20% deletion, and repair recovered only ~0.5 pts at ~80 ms per 1,000 deletions (indicative only) — [aicassindra HNSW deep-dive](https://aicassindra.com/blogs/algorithms/hnsw_navigable_small_world.html); [Ken Walger](https://www.kenwalger.com/blog/ai/vector-search-at-scale-why-your-index-isnt-as-healthy-as-you-think/); [aicassindra freshness](https://aicassindra.com/blogs/ai-data/index-freshness.html)
- Binary graph indexes do work: VSAG hgraph on 988k x 256-bit reaches 0.9914 recall@10 at 15.9k QPS vs ~1.5k QPS brute force (~10x faster) — [VSAG PR #3291](https://github.com/antgroup/vsag/pull/3291)

### Inferences
- For 700k x 384-d with M=16: graph ≈ 700k x (2 x 16 x 4 B layer-0 + ~10% upper) ≈ 700k x ~140 B ≈ 100 MB (derived), about 3x the 34 MB binary codes. A float HNSW also holds 700k x 1,536 B = 1.08 GB of vectors (derived).
- ~10x QPS from a graph matters for servers handling many queries per second. A desktop runs one query at a time, so 0.7 ms vs 0.07 ms is imperceptible. The brute-force scan's simplicity, exact recall within the binary space, and O(1) insert/delete (append and tombstone bitmap, then compact) win at this scale.

### Gaps
- Did not retrieve ann-benchmarks.com plots, LanceDB IVF-PQ, DiskANN, or usearch 1M–5M numbers this session (sites blocked or not reached).

## 5. sqlite-vec, Rust crates, and Meilisearch arroy/hannoy experience

### Takeaway
sqlite-vec's bit-vector brute force is fast at 100k but has no published 1M bit benchmark. Meilisearch moved from arroy (trees) to hannoy (HNSW-style graph on LMDB) for a ~5–10x speedup. Its BQ without rescoring hurt relevance noticeably. Rust options exist (simsimd, usearch, hnsw_rs, instant-distance, arroy, hannoy, lancedb), but a hand-rolled XOR+popcount scan with simsimd or `std::arch` kernels is small and fits the design.

### Cited Findings
- sqlite-vec v0.1.0 (Aug 2024): at 100k vectors, bit vectors even at 3072 dims query in **11 ms**. "The limits of sqlite-vec really show at 1 million vectors" (that statement is about floats). No 1M bit-vector timing is published (snippet) — [alexgarcia.xyz sqlite-vec v0.1.0](https://alexgarcia.xyz/blog/2024/sqlite-vec-stable-release/index.html); author HN comment: "brute-force hamming distance is surprisingly super fast" — [HN](https://news.ycombinator.com/item?id=40244002)
- A different project, sqliteai/sqlite-vector: 1M x 768 float32 exact scan **484.4 ms/query** on Apple M5 Pro (snippet) — [sqlite-vector README](https://github.com/sqliteai/sqlite-vector/blob/main/README.md)
- Meilisearch hannoy vs arroy (docs): 768-d build 2,387 s -> 506 s, search 190 ms -> 29 ms. 1536-d quantized build 141 s -> 67 s, search 168 ms -> 13 ms. On 1M docs, quantized hannoy built in 418 s at 433 MiB on disk vs full precision 506 s at 4.03 GiB, with search ~33 ms vs ~30 ms (snippet) — [Meilisearch hannoy docs](https://www.meilisearch.com/docs/resources/internals/hannoy); [Kerollmops: trees to graphs](https://blog.kerollmops.com/from-trees-to-graphs-speeding-up-vector-search-10x-with-hannoy)
- arroy BQ, 3072-d: indexing 1,219 s -> 235 s, disk 13 GiB -> 2 GiB, Recall@20 0.82 -> 0.70 (snippet) — [Kerollmops BQ post](https://blog.kerollmops.com/meilisearch-indexes-embeddings-7x-faster-with-binary-quantization); [arroy BQ issue #69](https://github.com/meilisearch/arroy/issues/69)
- Rust crate `hamming-bitwise-fast` benchmarks against simsimd's runtime-dispatched VPOPCNTDQ path — [lib.rs](https://lib.rs/crates/hamming-bitwise-fast)

### Inferences
- Meilisearch's 13–33 ms graph-search latencies at 1M (LMDB-backed, disk-oriented) are slower than the derived 1–5 ms in-RAM binary scan. Their recall loss without rescoring supports keeping a rescoring tier.
- Build times of hundreds of seconds for 1M vectors in a graph index are a real cost for a desktop daemon that must index in the background and survive restarts. A flat binary array has no build step beyond quantization.

### Gaps
- Did not verify current (late 2026) API status or known issues of the simsimd/usearch/hnsw_rs/instant-distance/lancedb Rust crates. No 1M bit-vector benchmark for sqlite-vec exists in what I found.

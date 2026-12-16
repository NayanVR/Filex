# Speed is solved; relevance decides semantic search

The proposed engine holds up on speed. On our test machine, a brute-force Hamming scan over 700k unique filenames (384-bit codes, 34 MB) took **about 2 ms on one thread and under 1 ms on four**. Rescoring the top 2,000 candidates with int8 vectors added **about 0.5–0.7 ms**. A small int8 encoder embedded a short query in **about 1.5–3 ms**. Published bandwidth figures put the same pipeline at **about 9–15 ms on an ordinary laptop**, so merging semantic results 15–25 ms after the instant lexical results is realistic. Dropping HNSW is the right call at this scale. The parts that do not hold up are elsewhere.

First, there is **no published evidence that embedding bare filenames helps people find files**. Users navigate to files 56–68% of the time and search only 4–15% of the time. Their queries average about 1.6 words and are fragments of a remembered name. Dense models are measurably worse than lexical matching on that kind of exact-token, rare-entity text (BM25 72.0% vs DPR 49.7% top-20 on EntityQuestions).

Second, **binary recall at 384 dimensions is the weakest quantization regime** and has not been measured on filenames. Binary-only recall is about 0.55–0.75, and the design relies on the deep 2,000-candidate rescore pool to recover it.

Third, the full stack would **multiply Filex's memory footprint several times over**. The binary codes alone (34 MB) are about two-thirds of today's entire 50 MB name index, and an in-RAM int8 rescoring tier (269 MB) would be about five times it.

Content embedding is where semantic search has clear value, but it costs **minutes to hours of compute per corpus, plus OCR at roughly 100× that**. Microsoft's NPU-backed version still had not finished one reviewer's files after a night on AC power.

The recommendation is to keep the retrieval architecture, with these changes:

- Embed folder and path context, not just the bare name.
- Never let semantic hits reorder exact lexical matches.
- Test float-query-on-binary rescoring before adding an int8 tier.
- Gate the whole feature on a filename relevance experiment that runs before any model is chosen.

This is Phase 3 work under `CLAUDE.md`, so nothing here should be built yet. The measurements and an evaluation plan can be prepared ahead of time.

**How to read the numbers.** Four kinds of source back the figures in this report. Each figure is tagged with its kind.

| Tag | Meaning |
|---|---|
| **[in-house proxy]** | We ran these benchmarks ourselves on 2026-12-16. The machine was a virtualized Granite Rapids-class Xeon with 4 vCPUs, a shared 504 MiB L3, and AVX-512 VPOPCNTDQ, VNNI and AMX. Most laptops have none of those three instruction sets and only 12–36 MB of L3. The embedding models had **random weights in the real architectures' shapes**, because huggingface.co was blocked from the session. The numbers therefore measure latency, load time and memory, never quality. |
| **[snippet]** | Seen only in a search-engine excerpt or a secondary summary. The primary page could not be fetched, so the figure is unverified. |
| **[vendor]** | A self-reported marketing or documentation claim. |
| **[derived]** | Arithmetic from cited inputs, with the working shown. |

## A 700k-name binary scan costs about 1–5 ms, so HNSW buys nothing

The core retrieval claim is sound. Our scan stored each item as contiguous `u64` words and computed XOR plus popcount, writing a 16-bit distance per item. It selected the top 2,000 with a two-pass counting histogram, which works because Hamming distances are small integers. With the code array in cache, it covered **700k × 384-bit codes in 1.92 ms median on one thread (17.5 GB/s) and 0.70 ms on four**. After evicting the last-level cache before each query, the same scan took **5.31 ms on one thread and 2.73 ms on four** [in-house proxy] ([in-house notes](../research_notes/Local%20semantic%20file%20search/in_house_measurements.md)).

Two implementation details mattered in the measurements. A bounded binary heap was **20–80% slower than histogram selection** at k = 2,000. Rescoring 2,000 random candidates with 384-d int8 dot products cost **0.49 ms warm and 0.68 ms with a thrashed cache**. Rescoring with fp32 cost about the same (0.63–0.68 ms), because the time goes to gathering scattered rows from memory, not to arithmetic. int8's advantage is therefore storage (269 MB vs 1.07 GB), not speed [in-house proxy].

Published measurements land in the same range on other hardware. A faiss issue from October 2026, run on a weak 2-core Kaggle Xeon, measured **1M × 1024-bit at 20.36 ms on one thread, about 6.3 GB/s**. Stock faiss got slower with four threads (27.36 ms), because its parallel loop runs over queries rather than over the database. That issue also binarized **99,936 real all-MiniLM-L6-v2 vectors to 384 bits and scanned them in 0.747 ms, or 0.370 ms after a patch** ([faiss #5700](https://github.com/facebookresearch/faiss/issues/5700)). On AMD Zen 5 with a VPOPCNTDQ kernel, VSAG brute-forced 988k × 256-bit codes at **1,533 queries/s, about 0.65 ms per query or roughly 48 GB/s effective** ([VSAG PR #3291](https://github.com/antgroup/vsag/pull/3291)). The thread count for that run was not stated.

**Table 1. Hamming scan latency, top-2,000 included unless noted**

| Workload (codes size) | In-house, 1 thread, warm | In-house, 4 threads, warm | In-house, cold cache (1 thread / 4 threads) | Derived @ 6.3 GB/s (weak core) | Derived @ 13–15 GB/s | Derived @ 48 GB/s (Zen 5) |
|---|---|---|---|---|---|---|
| 700k × 384-bit (34 MB) | 2.05 ms | 0.96 ms | 5.31 / 2.73 ms (scan only) | 5.3 ms | 2.2–2.6 ms | 0.70 ms |
| 2M × 384-bit (96 MB) | 11.48 ms | 2.51 ms | not run | 15.2 ms | 6.4–7.4 ms | 2.0 ms |
| 3M × 512-bit (192 MB) | 18.20 ms | 5.35 ms | not run | 30.5 ms | 12.8–14.8 ms | 4.0 ms |
| 3M × 768-bit (288 MB) | 27.26 ms | 9.20 ms | 27.04 / 10.36 ms (scan only) | 45.7 ms | 19–22 ms | 6.0 ms |

Sources: in-house columns are from our benchmark (30 reps warm, 15 reps cold) [in-house proxy]. The derived columns use bandwidths taken from [faiss #5700](https://github.com/facebookresearch/faiss/issues/5700) and [VSAG PR #3291](https://github.com/antgroup/vsag/pull/3291) [derived].

The table shows where "near instant" breaks. Deduplicated unique names (700k) stay comfortably under a 16 ms frame even on a weak core. Embedding every one of the 2M files individually stays under a frame only if the scan uses several threads. A content sidecar in the millions of chunks at 768 bits misses the frame on a single thread. That supports keeping the name scan and the content sidecar as separate segments, sized independently, and it supports **always splitting the scan across a persistent thread pool**. Faiss's single-query threading bug shows what happens otherwise.

HNSW is not worth it here. A graph with M = 16 adds roughly **140 B of links per vector, about 100 MB for 700k items** [derived]. That is about three times the size of the binary codes themselves ([arc-labs](https://arc-labs.ai/learn/hnsw-tuning); [zeroentropy](https://www.zeroentropy.dev/concepts/hnsw/)).

Deletes in HNSW are tombstones. Slot-reuse strategies leave unreachable nodes that accumulate as files churn ([arXiv 2407.07871](https://arxiv.org/pdf/2407.07871)), and practitioners report recall drifting until the index is rebuilt ([Ken Walger](https://www.kenwalger.com/blog/ai/vector-search-at-scale-why-your-index-isnt-as-healthy-as-you-think/)). Builds cost minutes. Meilisearch's graph index took **418–506 s to build 1M documents** and still answered in **13–33 ms** [snippet] ([Meilisearch hannoy docs](https://www.meilisearch.com/docs/resources/internals/hannoy)). That is slower than the flat in-RAM scan.

A graph does buy about **10× throughput** (VSAG's hgraph: 0.9914 recall@10 at 15.9k queries/s vs about 1.5k for brute force) ([VSAG PR #3291](https://github.com/antgroup/vsag/pull/3291)). That matters to a server answering many queries at once. A desktop runs one query at a time, and the difference between 0.7 ms and 0.07 ms is imperceptible. A flat array also fits Filex's existing segment model directly. New unique names can be appended to the WAL and overlay, deletions recorded in a tombstone bitmap, and the immutable `.fx2`-style segments compacted in the worker process. There is no graph to repair.

The scan has two open risks, and neither was measured. **No laptop was benchmarked**: there is no Apple M-series, AVX2-only x86 or Snapdragon measurement. **No scan was run against a page-cache-cold memory-mapped file.** After the machine has been idle, the first semantic query could pay for page faults across all 34 MB of codes, which would cost far more than the scan itself. The codes should be prefaulted or locked in memory once semantic search is enabled ([quantization notes](../research_notes/Local%20semantic%20file%20search/quantization_and_scan.md)).

## Query embedding fits in 2–6 ms; model choice sets the quality ceiling

Embedding the query is not the bottleneck for any small model. With onnxruntime, batch 1 and a 12-token query, the random-weight proxies took the following times [in-house proxy]:

| Proxy shape | 1 thread | 4 threads |
|---|---|---|
| 6-layer, 384 hidden (the shape of all-MiniLM-L6-v2 and arctic-embed-xs), int8 | 1.47 ms | 1.21 ms |
| 6-layer, 384 hidden, fp32 | about 2.5–3 ms | — |
| 12-layer, 384 hidden (the shape of bge-small-en-v1.5), int8 | 2.41–2.86 ms | 2.03 ms |
| 12-layer, 384 hidden, fp32 | about 10 ms | — |

Tokenization took **12.5 µs**. A potion-style static model (table lookup plus mean) took **24 µs per query** [in-house proxy].

These numbers flatter consumer hardware. int8's roughly 4× speedup on the 12-layer model depends on VNNI and AMX, which most laptops lack. Published third-party figures are slower, with hardware not stated: **all-MiniLM-L6-v2 at 6.2 ms p50** ([General Compute](https://www.generalcompute.com/blog/embedding-model-benchmarks-speed-vs-quality-for-rag-retrieval)) [snippet], and **multilingual-e5-small int8 at about 5 ms per query on one thread in transformers.js** ([GitHub issue #765](https://github.com/Natively-AI-assistant/natively-cluely-ai-assistant/issues/765)) [snippet]. The 300–600M-parameter models are an order of magnitude slower: **Qwen3-Embedding-0.6B at 32–63 ms per short query** ([General Compute](https://www.generalcompute.com/blog/embedding-model-benchmarks-speed-vs-quality-for-rag-retrieval); [brigade PR #2217](https://github.com/escoffier-labs/brigade/pull/2217)) [snippet].

**Table 2. Model quality vs CPU latency**

| Model (params, dims) | MTEB retrieval | Query latency, CPU, batch 1 | Size / RSS | Notes |
|---|---|---|---|---|
| potion-retrieval-32M / potion-base-8M (static) | 34.6 / 31.2 (eng v2, 256-d) | **0.024 ms** [in-house proxy, shape only] | about 30 MB [snippet] | MIT licence. 81% of MiniLM on retrieval ([MinishLab results](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)) |
| all-MiniLM-L6-v2 (22.7M, 384) | 42.9 (eng v2) | 1.2–1.5 ms int8 [in-house proxy]; 6.2 ms p50 [snippet] | 23 MB int8; RSS about 90 MB [in-house proxy] | The weakest small transformer on retrieval ([MinishLab results](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)) |
| snowflake-arctic-embed-xs (about 22M, 384) | 50.15 [snippet] | same shape as MiniLM: about 1.2–1.5 ms int8 [in-house proxy] | about 23 MB int8 [derived] | Apache-2.0 ([Arctic-Embed paper](https://arxiv.org/html/2405.05374v1)) |
| e5-small-v2 (33M, 384) | 48.5–49 (eng v2) [snippet] | about 2–2.9 ms int8 [in-house proxy] | 33 MB int8; RSS about 100 MB [in-house proxy] | Needs `query:` / `passage:` prefixes ([Granite R2 paper](https://arxiv.org/pdf/2508.21085)) |
| snowflake-arctic-embed-s (33M, 384) | 51.98 [snippet] | about 2–2.9 ms int8 [in-house proxy] | about 33 MB int8 | ([NVIDIA NIM ref](https://docs.api.nvidia.com/nim/reference/snowflake-arctic-embed-l)) |
| bge-small-en-v1.5 (33M, 384) | about 52 (MTEB v1) [snippet] | 2.4–2.9 ms int8 [in-house proxy]; "<5 ms" [snippet] | 33 MB int8 | ([insiderllm](https://insiderllm.com/guides/embedding-models-rag/)) |
| granite-embedding-small-english-r2 | 53.9 (eng v2) [snippet] | not measured | — | ([Granite R2 paper](https://arxiv.org/pdf/2508.21085)) |
| multilingual-e5-small (118M, 384) | — | about 2–2.8 ms int8 [in-house proxy]; about 5 ms [snippet] | 118 MB int8; RSS 259 MB int8 / 869 MB fp32 [in-house proxy] | Most of the parameters are a 250k-token vocabulary |
| EmbeddingGemma-300M (308M, 768, MRL) | eng v2 mean 69.67 [secondary snippet] | no CPU number; "<15 ms at 256 tokens on EdgeTPU" [vendor] | "<200 MB RAM" quantized [vendor] | Gemma licence. Best open multilingual model under 500M ([Google blog](https://developers.googleblog.com/en/introducing-embeddinggemma/)) |
| Qwen3-Embedding-0.6B (0.6B, up to 1024) | 61.82 (MTEB-R eng v2) [snippet] | 32–63 ms [snippet] | 639 MB Q8 GGUF; out-of-memory at a 512 MB cap [snippet] | Apache-2.0 ([arXiv 2506.05176](https://arxiv.org/pdf/2506.05176)) |

Quantizing model weights to int8 is close to free in quality. Intel reports **under 1.55% retrieval loss** for int8 BGE models ([HF Intel blog](https://huggingface.co/blog/intel-fast-embedding)) [snippet]. OpenVINO static int8 reports **−0.36% for 4.78× throughput** ([tomaarsen](https://huggingface.co/posts/tomaarsen/232920597638334)) [snippet].

The practical choice is between the 33M-class English BERTs (about 50 retrieval, 2–6 ms) and the multilingual options. The multilingual models cost **3–20× more memory** and, for the LLM-derived ones, push query latency past a frame. English-only models will handle CJK filenames poorly ([models notes](../research_notes/Local%20semantic%20file%20search/models_latency_matryoshka.md)). That is a real gap for a cross-platform explorer and needs an explicit product decision. A static model is about 100× cheaper per query and could embed all 700k names in **about 17 s** (700k × 24 µs) [derived]. It gives up **roughly 15–30% of retrieval quality**, and no one has measured how it does on filenames specifically.

The worker process is justified by memory. Peak RSS ranged from **87–102 MB for int8 English small models to 259 MB (int8) or 869 MB (fp32) for the multilingual 12-layer model**. Time from process spawn to first embedding was **135–330 ms**, of which about 80–90 ms was the Python import that a Rust host using `ort` would avoid [in-house proxy]. A resident, lazily warmed worker hides the load cost completely. A per-query cold start would not.

`ort` is the only Rust runtime with one API across CoreML, DirectML, QNN and OpenVINO. Its 2.0 release was still at rc.12–rc.13. A stock ONNX Runtime shared library is **about 27 MB**, and an operator-reduced build is **about 11 MB** ([capacitor-onnx notes](https://raw.githubusercontent.com/cantoo-scribe/capacitor-onnx/HEAD/docs/reduced-onnx.md); [docs.rs ort](https://docs.rs/crate/ort/latest/source/src/ep/mod.rs)). Query-time embedding should stay on the CPU. FastEmbed's Core ML path was 4.5× faster for batches on an M2 Max but **0.9× of CPU speed for single queries** ([Qdrant fastembed 0.10](https://qdrant.tech/blog/fastembed-0.10.x/)) [snippet].

## Binary codes need a deep rescore pool at 384 dimensions

Binary quantization depends on dimension and on the model, and 384 dimensions is the unfavourable end. Retention after binary search plus rescoring varies widely by model. Two figures come from the primary sources. Qdrant's own benchmark shows that **512-d OpenAI vectors keep only 53–55% recall without rescoring**, and that extra oversampling gives diminishing returns at low dimensions ([Qdrant landing_page article](https://github.com/qdrant/landing_page/blob/master/qdrant-landing/content/articles/binary-quantization-openai.md)). Elastic measured **about 74% one-bit recall on e5-small (384-d)** before reranking, and noted that at this dimension one-bit search "isn't that much faster than our optimized int4" ([Elastic BBQ](https://www.elastic.co/search-labs/blog/better-binary-quantization-lucene-elasticsearch)) [snippet].

**Table 3. Quantization retention**

| Scheme | Model / dims | Retention or recall | Source |
|---|---|---|---|
| Binary, no rescore | mxbai-embed-large-v1, 1024 | 92.53% of NDCG@10 | [HF blog](https://huggingface.co/blog/embedding-quantization) [snippet] |
| Binary + float-query rescore | mxbai-embed-large-v1, 1024 | 96.45% | [HF blog](https://huggingface.co/blog/embedding-quantization) [snippet] |
| Binary + rescore | **all-MiniLM-L6-v2, 384** | **93.79%** | [dev.to summary of HF blog](https://dev.to/m_t_ramkrushna/your-vector-index-is-32x-bigger-than-it-needs-to-be-embedding-quantization-with-rescoring-monday-2n67) [secondary, unverified] |
| Binary + rescore | nomic-embed-text-v1.5, 768 | 87.7% | same [secondary, unverified] |
| Binary + rescore | **e5-base-v2, 768** | **74.77%** | same [secondary, unverified] |
| Binary, no rescore / 3× oversample + rescore | OpenAI 3-large, 3072 | about 76–77% / 0.9966 recall | [Qdrant article](https://github.com/qdrant/landing_page/blob/master/qdrant-landing/content/articles/binary-quantization-openai.md) |
| Binary, no rescore / with rescore | OpenAI 3-small, 512 | **53–55% / 71–91%** | [Qdrant article](https://github.com/qdrant/landing_page/blob/master/qdrant-landing/content/articles/binary-quantization-openai.md) |
| One-bit (BBQ), before rerank | **e5-small, 384** | **about 74% recall** | [Elastic BBQ](https://www.elastic.co/search-labs/blog/better-binary-quantization-lucene-elasticsearch) [snippet] |
| Binary, no rescore, 3072-d | Meilisearch arroy | Recall@20 0.82 → 0.70 | [Kerollmops](https://blog.kerollmops.com/meilisearch-indexes-embeddings-7x-faster-with-binary-quantization) [snippet] |
| int8, with rescore | mxbai-embed-large-v1 | 99.3% (about 97% raw) | [Philipp Schmid](https://x.com/_philschmid/status/1771205740562125160) [snippet] |
| MRL 256-d int8 / 256-d int4 | arctic-embed-m-v1.5 | 54.2 / 53.7 vs 55.1 retrieval at full size (about 99% / 98%) | [Snowflake blog](https://www.snowflake.com/en/engineering-blog/arctic-embed-m-v1-5-enterprise-retrieval) [snippet] |
| MRL 512 / 256 / 128 / 64-d | nomic-embed-text-v1.5 | 99.5% / 98.0% / 95.3% / 90.1% of MTEB average | [model card](https://huggingface.co/nomic-ai/nomic-embed-text-v1.5) [snippet] |

The design's 2,000-candidate rescore pool is the right instinct, but it has not been tested. For a top-10 or top-20 result list it oversamples **100–200×**, far beyond the vendor default of 3–4×. That pool is probably what rescues a 384-d model, and it costs under 1 ms [in-house proxy]. However, **no published measurement covers a fixed 1–2k pool at 384 dimensions**, and our own recall check on filenames could not run without real model weights. Model choice matters more than dimension: MiniLM at 384-d retains about 94%, while e5-base at 768-d retains about 75% ([quantization notes](../research_notes/Local%20semantic%20file%20search/quantization_and_scan.md)). The model and the quantizer have to be chosen together, on filename data.

The memory budget needs rethinking. Filex's whole name index uses about 50 MB of RAM. The binary codes add **33.6 MB**. An int8 rescoring tier is **269 MB** and an fp32 tier **1.07 GB** at 700k × 384 [derived], before counting the worker's 90–260 MB of model RSS. For scale, Everything holds about **100–150 MB per million files** for its entire index ([voidtools forum](https://voidtools.com/forum/viewtopic.php?p=28034); [voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=75831)).

Three cheaper rescoring paths exist:

- **Rescore the binary codes against the float query.** The HF study's 96.45% figure is binary search followed by rescoring with the float32 query. This needs no int8 tier at all.
- **Keep the int8 tier on disk, memory-mapped.** The sentence-transformers 41M-document demo keeps 47.5 GB of int8 on disk and holds only the 5.2 GB binary index in RAM ([sentence-transformers README](https://github.com/huggingface/sentence-transformers/blob/main/examples/sentence_transformer/applications/embedding-quantization/README.md)). The catch is that a cold rescore of 2,000 random rows becomes up to 2,000 page faults, which is unmeasured.
- **Use a Matryoshka model at 256 dimensions.** Binary codes drop to 22 MB and int8 to 179 MB [derived], at about 1–2% quality cost.

## Filenames, not latency, are the weak link

The hardest question is whether filename-only semantics is worth building. The literature says its payoff is narrow.

In a TOIS 2008 study, people retrieved files by **navigation 56–68% of the time and by search only 4–15%**. Better desktop search engines had a "limited and inconsistent" effect on that mix ([Bergman et al. PDF](https://www.tau.ac.il/education/muse/publications/101.pdf)). Fitchett and Cockburn's logged study confirmed that search is a last resort ([BL record](https://eld.bl.uk/catalog/100055984745_0x000001)). In Stuff I've Seen, queries averaged **about 1.6 words**, and people remembered attributes of the item (name fragments, dates, types) rather than its general topic ([Dumais slides](https://www.cs.nuim.ie/~lkelly/DS2010/SusanDumaisPresentation.pdf)). This evidence is old and was dominated by email, and there is no modern telemetry on how many queries are conceptual. Even so, it describes Filex's core workload: known-item re-finding by name fragment, which substring and fuzzy matching already serve.

Dense models fail in exactly that regime. On EntityQuestions, **BM25 reaches 72.0% top-20 accuracy against DPR's 49.7%**, and wins by 49.9 points on one relation type ([ACL Anthology](https://aclanthology.org/2021.emnlp-main.496)). BEIR found BM25 a robust zero-shot baseline that dense models often underperform out of domain ([BEIR](https://arxiv.org/pdf/2104.08663)). Practitioner demos show the specific failure filenames trigger: **"Pegasus 41" scored 0.8626 against 0.8713 for the correct "Pegasus 40"**, a difference of 0.009 cosine for a one-digit change ([Qdrant course](https://qdrant.tech/course/beginners/module-3/where-we-left-off/)). A dense model will place `invoice-2024-03` next to `invoice-2024-04` and `report_v3` next to `report_v4`. A name like `IMG_2041.jpg` has no meaning for an embedding to recover.

The positive evidence is real but indirect. Dropbox's Dash team got its best results by giving the **file path (path plus filename) its own embedding**, separate from the content embedding, which was truncated to 512 tokens ([Dropbox tech blog](https://dropbox.tech/machine-learning/selecting-model-semantic-search-dropbox-ai)) [snippet]. The lesson for Filex is to embed path context, not bare names. Filex deduplicates names, which makes path context cheap to add: embed the unique folder names once, and score a file by combining its name vector with the vectors of its ancestor folders. That avoids 2M per-file vectors (96 MB of codes and a 2.5–11 ms scan, Table 1). The approach is untested.

Fusion helps on average but is fragile. Elastic's reciprocal rank fusion (RRF) of BM25 with a learned sparse model raised BEIR NDCG@10 by **18% over BM25 and only 1.4% over the neural model alone** ([Elastic](https://www.elastic.co/search-labs/blog/improving-information-retrieval-elastic-stack-hybrid)). Bruch et al. found that a **tuned convex combination beats RRF** and that RRF is sensitive to its constant k ([arXiv 2210.11934](https://arxiv.org/abs/2210.11934)). One small filename-plus-content experiment found **RRF underperforming dense-only retrieval** ([Lexmoryn #1](https://github.com/hmetgundogdu/Lexmoryn/issues/1)).

Cross-encoder rerankers give the largest quality jumps: Azure reports NDCG@3 of **48.4 for hybrid vs 60.1 with a reranker** ([Microsoft Tech Community](https://techcommunity.microsoft.com/t5/azure-ai-foundry-blog/azure-ai-search-outperforming-vector-search-with-hybrid/ba-p/3929167)) [vendor, snippet]. They cost about **1.2–1.7 ms per document at p99 on an M4 Max** ([Qdrant](https://qdrant.tech/blog/oxidizing-cross-encoders/)), so reranking 50 candidates takes roughly 60 ms [derived]. That fits only on Enter or after a pause in typing, not on every keystroke.

**Table 4. How existing products fared**

| Product | Approach | Outcome |
|---|---|---|
| Windows "improved search" (Copilot+) | Semantic index alongside the classic indexer. Requires an NPU of 40+ TOPS; Snapdragon first | Model, dimensions and latency are unpublished. Microsoft advises staying plugged in for the first index ([PCMag via Yahoo](https://tech.yahoo.com/computing/articles/semantic-search-makes-copilot-pc-140000240.html)). PCMag found about half its files indexed after a night, Ableton not recognised as music software, a flamingo photo with no text not found, and no semantic search in Open/Save dialogs (same source; [The Register](https://www.theregister.com/2025/01/20/microsoft_unveils_windows_search_improvements/)) |
| Windows Recall | Encrypted screenshot vector DB | v1 database was described by researchers as mostly cleartext, extracted by TotalRecall; pulled and rebuilt around a VBS enclave ([Microsoft](https://blogs.windows.com/windowsexperience/2024/09/27/update-on-recall-security-and-privacy-architecture/)) |
| Apple Core Spotlight semantic | Apps donate items to a local semantic index | Developers report identical results with semantic search on and off more than a year after WWDC24 ([Apple forums 793867](https://developer.apple.com/forums/thread/793867)). Persistent complaints about corespotlightd and mds_stores CPU use ([OSXDaily](https://osxdaily.com/2026/05/29/fix-mds_stores-on-mac-using-excess-memory-cpu/)) |
| Zed | Semantic index | Removed in v0.128.3 "to redesign it from scratch" ([Zed release](https://github.com/zed-industries/zed/releases/tag/v0.128.3)) |
| Sourcegraph Cody | Embeddings for context | Dropped in January 2024 for search, which it said "works as well as embeddings and is sometimes better" [vendor] ([Cody PR #2879](https://github.com/sourcegraph/cody/pull/2879)) |
| Cursor | Merkle-tree-diffed chunk embeddings | Reportedly removed the codebase index in mid-2026 in favour of "Instant Grep" plus an agent; staff said semantic search "was no longer helping in a meaningful way" [snippet, unverified] ([HN](https://news.ycombinator.com/item?id=49487825)). This contradicts Cursor's own late-2025 claim of a 12.5% accuracy gain from semantic search |
| GitHub code search | n-gram inverted index, no embeddings | About 640 queries/s per 64-core host over 15.5B documents ([GitHub blog](https://github.blog/engineering/architecture-optimization/the-technology-behind-githubs-new-code-search/)) |
| Everything | Names only, in RAM | About 100–146 MB per 1M files; the lexical bar Filex already beats ([voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=75831)) |
| Obsidian Smart Connections / AnythingLLM | MiniLM-class model on CPU + LanceDB | Initial embedding stalled at 5,140 of 7,810 files and "locks up" the UI ([GitHub #597](https://www.github.com/brianpetro/obsidian-smart-connections/issues/597)). Changing the model forces a full re-embed ([AnythingLLM docs](https://docs.anythingllm.com/setup/embedder-configuration/overview)) |
| Rewind | Capture everything | Shut down after Meta acquired it in December 2025 ([TechCrunch](https://www.techcrunch.com/2025/12/05/meta-acquires-ai-device-startup-limitless/)) |

The code-tool retreat deserves a careful reading. Cursor, Zed and Sourcegraph pulled back because an LLM agent can iterate over grep, which covers for lexical misses. A person typing in a file explorer has no such loop, so semantic search keeps more value for vague-recall queries. That argument is about what semantic search could add, not evidence that it does. The OS vendors' track record shows that shipping it is hard even with NPUs and first-party access, and that users resent meaning-based hits displacing exact ones ([Michael Tsai](https://mjtsai.com/blog/2026/07/02/golden-gate-spotlight/)).

## Content indexing costs hours and watts, which is why everyone gates it

Content is where semantic search earns its keep, and it is the expensive part. There is no published data on how much document text a typical user has. Working assumption: **10k–100k documents of about 10 KB of text each, which is 60k–650k chunks at about 400 tokens** [derived].

**Table 5. Whole-corpus content embedding time, full speed, extraction excluded**

| Hardware / model | Rate | 60k chunks | 300k chunks | 650k chunks |
|---|---|---|---|---|
| M4 Max CPU, MiniLM ([Luxical paper](https://arxiv.org/pdf/2512.09015) via [summary](https://www.emergentmind.com/papers/2512.09015)) [secondary] | about 90/s | about 11 min | about 56 min | about 2.0 h |
| M4 GPU (MPS), bge-small ([HF forum](https://discuss.huggingface.co/t/best-local-embedding-model-for-job-posting-search-on-a-16-gb-m4-mac/183201)) [snippet] | about 366/s | about 3 min | about 14 min | about 30 min |
| Snapdragon X Elite NPU, MiniLM, 1.3–1.8 ms per 128 tokens ([Qualcomm](https://huggingface.co/qualcomm/MiniLM-v2)) [vendor], extrapolated to longer chunks | about 150–350/s | 3–7 min | 14–33 min | 31–72 min |
| EmbeddingGemma on EdgeTPU, "<15 ms" ([Google](https://developers.googleblog.com/en/introducing-embeddinggemma/)) [vendor] | about 67/s | about 15 min | about 75 min | about 2.7 h |
| Qwen3-Embedding-0.6B, M4 Max CPU (Luxical) [secondary] | about 5/s | about 3.3 h | about 17 h | about 36 h |

All rows are [derived] from the cited rates. Background scheduling, user contention and E-core confinement stretch them several times over.

Energy follows from those times. Apple M-series packages draw **from a few watts to about 20 W** under sustained compute ([arXiv 2502.05317](https://arxiv.org/html/2502.05317v1)), so an hour of embedding costs about **10–20 Wh**. That is roughly 15–40% of a 50–70 Wh battery (assumed size) [derived]. The ANE drew **about 1–2.8 W** in one anecdotal DistilBERT test ([anentropic experiments](https://github.com/anentropic/experiments-coreml-ane-distilbert)), but only with Apple's model rewrites ([Apple ML Research](https://machinelearning.apple.com/research/neural-engine-transformers)).

Extraction from born-digital PDFs is cheap at **1.4–2.8 ms per page** ([rpdfium benchmark](https://retsef.github.io/rpdfium/benchmarks/raw-text); [LlamaIndex](https://www.llamaindex.ai/blog/liteparse-updates-september-2026)). OCR is not: it costs **0.17–4.85 s per page**, so 200k pages becomes **about 9–43 CPU-hours**, roughly 100× the embedding cost [derived] ([Hivenet](https://www.hivenet.com/post/paddleocr-vs-tesseract-invoice-ocr); [Codesota](https://codesota.com/ocr/paddleocr-vs-tesseract)).

The filename tier is cheap by comparison. At the proxy's single-thread rate of about 680 names/s, the 700k unique names take **about 4–17 minutes** on this server, depending on 1–4 threads, and several times longer on a laptop without VNNI [derived from in-house proxy].

The OS tools for gating exist on all three platforms:

- **macOS:** background QoS confines threads to E-cores even when the P-cores are idle, and Spotlight runs this way ([Eclectic Light](https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/)).
- **Windows:** EcoQoS claims **up to 90% lower CPU power**, and Windows Search indexing already uses it ([Microsoft DevBlogs](https://devblogs.microsoft.com/sustainable-software/introducing-ecoqos/)) [vendor].
- **Linux:** nice and ioprio are the available mechanisms.

The proposal to index content only when idle and on AC power is therefore validated. Microsoft reached the same rule with first-party NPU access, and it still did not finish in a night. The rule needs resumable progress, visible status and per-folder opt-in. Without them, the result looks like the Smart Connections stalls or the corespotlightd complaints.

## Verdict on the proposed design, and the experiments to run first

**Table 6. Design elements, validated or refuted**

| Proposal | Verdict | Evidence and revision |
|---|---|---|
| Embed unique filenames | **Unproven on relevance.** Cheap on compute | No filename benchmark exists. Users mostly navigate, and queries are name fragments. Revision: embed unique folder names too and combine them along the path, following Dropbox's separate path embedding |
| Small int8 model, about 384 dims | **Validated on latency, open on quality** | 1.2–2.9 ms [in-house proxy] and about 5–6 ms [snippet]. Revision: shortlist arctic-embed-xs/s, bge-small and granite-small-r2. Decide multilingual support explicitly. Benchmark a static model as the floor |
| 1-bit codes, brute-force Hamming over everything | **Validated** | 700k × 384-bit takes about 1–2 ms warm and 2.7–5.3 ms cold [in-house proxy], and 2.2–5.3 ms at laptop-class bandwidth [derived]. Use histogram top-k and a persistent thread pool |
| Rescore the top 2,000 with int8 | **Validated on cost; memory needs revising** | Under 1 ms [in-house proxy], but 269 MB in RAM is about 5× the name index. Revision: try float-query-on-binary rescoring first, then a memory-mapped int8 tier, and test whether the pool can shrink to 500–1,000 |
| Avoid HNSW | **Validated** | Graph overhead is about 3× the codes, deletions degrade it under churn, and builds take minutes. A 10× throughput gain is irrelevant for one query at a time |
| Instant lexical, semantic merged about 15–25 ms later via fusion | **Validated on timing, revised on UX** | Estimated end to end: about 3–9 ms in-house and about 9–15 ms on a laptop (Table 7). Revision: lexical exact and prefix hits stay pinned. Semantic hits go only into slots below them or into a labelled section. Use a convex combination tuned on Filex data, not default RRF |
| Inference in a separate worker | **Validated** | RSS 87–259 MB and load 135–330 ms [in-house proxy]. Keep it resident while the feature is on. The daemon never links the model, which mirrors `daemon/builder.rs` |
| Content indexed only when idle and on AC | **Validated** | The Microsoft and PCMag experience, plus Table 5. Add EcoQoS and background QoS, resumability, embedding versioning (a model change forces a full re-embed), and no OCR in v1 |

**Table 7. Estimated per-query latency budget**

| Stage | In-house (Xeon, warm) | Laptop estimate | Basis |
|---|---|---|---|
| Tokenize | 0.012 ms | about 0.02 ms | [in-house proxy] |
| Query embed, 6–12 layer int8 | 1.2–2.9 ms | about 5–6 ms | [in-house proxy]; [snippet] |
| Hamming scan + top-2,000 (700k × 384) | 0.96–2.05 ms (2.7–5.3 ms cold) | 2.2–5.3 ms | [in-house proxy]; [derived] |
| int8 rescore of 2,000 | 0.5–0.7 ms | about 1 ms in RAM; page-cache-cold not measured | [in-house proxy] |
| IPC, fusion, layout | not measured | under one frame target | — |
| **Total** | **about 3–9 ms** | **about 9–15 ms plus a frame** | [derived] |

If a 300M+ model were used here, query embedding alone (30–65 ms) would break the budget.

The experiments should run in an order that can kill the feature cheaply.

**Experiment 1: relevance.** This is the gate and costs no engineering. Build a labelled set of a few hundred vague-recall queries over real, opt-in directory trees, alongside the known-item queries Filex already serves. Measure two things. First, how often lexical search fails while some embedding succeeds, comparing name alone, name plus folders, and a static model against two small transformers. Second, whether fusion hurts known-item ranking. If semantic results rarely rescue a query, filename semantics should be dropped, and Phase 3 should start with content.

**Experiment 2: binary recall.** On the same data, compare exact cosine top-10 against Hamming top-k for k of 200, 500 and 2,000, rescored three ways: float query on binary codes, int8, and float. Run this at 384 and 256 Matryoshka dimensions. This is the in-house check that could not run in this session (the plan is in the [in-house notes](../research_notes/Local%20semantic%20file%20search/in_house_measurements.md)).

**Experiment 3: laptop timing.** Rerun the scan and rescore benches on an Apple M-series machine, an AVX2-only x86 laptop and a Snapdragon X machine. Include page-cache-cold memory-mapped segments and battery-saver or E-core runs, and measure `ort` query latency, load time, RSS and binary size per OS.

**Experiment 4: bulk embedding cost.** Measure throughput and energy (`powermetrics`, EcoQoS) for embedding all 700k unique names and a 60k-chunk content sample. The results set the first-run and churn UX.

None of this should be implemented before the Phase 3 gate is lifted. Experiments 1–2 can be run as offline scripts that touch no Filex code.

## Conclusion

The research turns the question around. Latency is solved: a deduplicated 700k-name corpus is small enough that exact brute-force search over binary codes beats any index structure in simplicity, freshness and tail latency, with an order of magnitude of headroom on a modern laptop. Filex's deduplication of names is a structural advantage that most semantic-search products lack. The unresolved risks are relevance, memory and multilingual coverage. Relevance means whether meaning in a 2–5-word filename ever beats a fuzzy substring match for real queries. Memory means whether a feature for a minority of searches may triple or quintuple a footprint that is currently best in class. No benchmark anywhere answers the relevance question for filenames, and the industry trend is away from embeddings wherever a strong lexical index exists.

The defensible path is therefore evaluation-first. Build the labelled filename and path query set before choosing a model. Treat path and folder context as the unit of meaning, not the bare name. Treat content embedding, gated by idle time and AC power, as the likely real product, with filename semantics as a cheap, deduplicated add-on that earns its place only if Experiment 1 shows that it rescues queries lexical search misses.

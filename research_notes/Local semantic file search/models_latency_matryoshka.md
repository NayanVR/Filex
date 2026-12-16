# Small text-embedding models for local CPU semantic search: quality, latency, Matryoshka

Research date: 2026-12-16. Method note: in this cloud session, huggingface.co, arxiv.org, sbert.net, qdrant.tech and most blogs were NOT reachable for direct fetch (DNS blocked by the session network policy). Only raw.githubusercontent.com was fetched directly. Everything else comes from web-search result excerpts, which quote the pages but may miss context. Numbers marked **[excerpt]** came that way. Re-verify them against the source before putting them into a decision doc. Items marked **[recalled, unverified]** are from model-card knowledge and were not confirmed this session.

## Q1. MTEB retrieval scores per model, and how much static embeddings (model2vec/potion) lose

### Takeaway
On MTEB(eng, v2) retrieval, the strongest static model (potion-retrieval-32M, about 34.6–35.1) reaches only about 81% of all-MiniLM-L6-v2 (42.9). MiniLM is itself the weakest of the small transformers. bge-small, e5-small, arctic-embed-xs/s and granite-small sit around 48–54. The sub-1B leaders, EmbeddingGemma-300M and Qwen3-Embedding-0.6B, reach about 61.8 retrieval and 69.7–70.7 overall on Eng v2. In short: static ≈ 35, small BERTs ≈ 50, 300M–600M LLM-derived models ≈ 60+.

### Cited findings

**Static embeddings vs MiniLM: MTEB(eng, v2), 41 tasks, static models at 256 dims (MinishLab results table, fetched directly):**

| Model | Mean (Task) | Retrieval |
|---|---|---|
| all-MiniLM-L6-v2 (transformer) | 59.03 | 42.92 |
| blink-8M (static) | 55.35 | 38.86 |
| lattice-retrieval (static) | 55.24 | 38.01 |
| bekko-static-embedding-v1 | 55.21 | 37.62 |
| potion-base-32M | 54.02 | 31.94 |
| potion-retrieval-32M | 53.70 | 34.64 |
| potion-base-8M | 53.30 | 31.22 |
| static-retrieval-mrl-en-v1 (sentence-transformers) | 52.00 | 33.87 |
| GloVe 300d | 46.13 | 21.80 |

Source: [MinishLab model2vec results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)
- The potion-retrieval-32M model card states a different MTEB Retrieval figure, 35.06, which it calls 81.69% of all-MiniLM-L6-v2's 42.92. On the card's table, static-retrieval-mrl-en-v1 scores 34.95 and potion-base-32M scores 32.67 **[excerpt]**. The card and the repo's v2 table (34.64) disagree slightly, probably because they use different task sets or versions. — [potion-retrieval-32M card](https://huggingface.co/minishlab/potion-retrieval-32M)
- An older secondary summary gives potion-base-8M about 92% of MiniLM's quality on MTEB (51.32 vs 55.80 average, an older MTEB v1-style average). The model2vec README lists MiniLM at 56.08 "Avg (All)" **[excerpt]**. — [model2vec on PyPI](https://pypi.org/project/model2vec/), [GitHub](https://github.com/MinishLab/model2vec)
- Inference: static models lose a much smaller share on overall MTEB (about 90–94% of MiniLM) than on retrieval (about 73–82% of MiniLM). Retrieval is the task type that matters for search.

**Speedup claims for static embeddings (vendor claims, no hardware disclosed):**
- Model2Vec claims CPU inference "up to 500x faster" than the original model. The potion-base-8M card puts it at "around 500 times faster than the BGE teacher" (bge-base-en-v1.5), not MiniLM. No CPU, batch size or sentence length is disclosed **[excerpt]**. — [model2vec PyPI](https://www.pypi.org/project/model2vec/0.4.0), [AlphaSignal summary](https://alphasignal.ai/model/minish-lab-s-potion-base-8m-runs-500x-faster-than-transformers-at-30mb)
- The MinishLab results page says that, for its speed plot, all models encoded the same 1,000 Wikipedia articles on CPU. The CPU is not named and no sentences/s numbers are given. — [results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)
- In the classification-training section of the same README, throughput in samples/s, hardware unspecified: model2vec+logreg 32,869; model2vec full finetune 81,018; tfidf 93,718; fasttext 96,288; setfit 1,010; MiniLM full finetune 274. That makes model2vec about 120–300x faster than a MiniLM pipeline in this setup. — [results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)

**Small transformers (MTEB retrieval, nDCG@10 averages):**
- snowflake-arctic-embed-xs: 50.15 retrieval, about 22M params (the paper says about 23M), 384 dims **[excerpt]**. — [NVIDIA NIM card for arctic-embed](https://build.nvidia.com/snowflake/arctic-embed-l/modelcard), [Arctic-Embed paper](https://arxiv.org/html/2405.05374v1)
- snowflake-arctic-embed-s: 51.98 retrieval, about 33M params, 384 dims **[excerpt]**. — [NVIDIA NIM reference](https://docs.api.nvidia.com/nim/reference/snowflake-arctic-embed-l)
- e5-small-v2: MTEB v2 retrieval average 49 in one table of the Granite R2 paper and 48.5 in another. In the same paper, granite-embedding-small-english-r2 scores 53.9 **[excerpt]**. — [Granite Embedding R2, arXiv 2508.21085](https://arxiv.org/pdf/2508.21085)
- bge-small-en-v1.5: listed at about 52 (MTEB v1 retrieval) with <5 ms per query in a third-party guide whose method is unstated **[excerpt]**. — [insiderllm guide](https://insiderllm.com/guides/embedding-models-rag/)
- arctic-embed-m-v1.5 (109M): 55.1 MTEB retrieval at 768 dims (int8 baseline) **[excerpt]**. — [Snowflake blog](https://www.snowflake.com/en/engineering-blog/arctic-embed-m-v1-5-enterprise-retrieval)
- nomic-embed-text-v1.5: 62.28 MTEB v1 overall average at 768 dims, 8192 max tokens **[excerpt]**. — [model card](https://huggingface.co/nomic-ai/nomic-embed-text-v1.5)
- nomic-embed-text-v2-moe: 475M total params, 305M active, 52.86 BEIR, 65.80 MIRACL **[excerpt]**. — [arXiv 2502.07972](https://arxiv.org/html/2502.07972v1), [model card](https://huggingface.co/nomic-ai/nomic-embed-text-v2-moe)
- jina-embeddings-v3: 572M params, 1024 dims, 53.88 BEIR, 61.20 MIRACL, as reported in Nomic's comparison table **[excerpt]**. — [arXiv 2502.07972](https://arxiv.org/html/2502.07972v1)

**Sub-1B LLM-derived models:**
- Qwen3-Embedding-0.6B: mean task scores of 64.33 MMTEB, 70.70 MTEB(eng, v2), 66.33 CMTEB, 75.41 MTEB-Code. Retrieval subset MTEB-R (eng v2) is 61.82; MMTEB-R is 64.64 **[excerpt]**. — [Qwen3 Embedding paper, arXiv 2506.05176](https://arxiv.org/pdf/2506.05176), [Qwen blog](https://qwenlm.github.io/blog/qwen3-embedding)
- EmbeddingGemma-300M: claims #1 under 500M params on MTEB multilingual, English and code, and 8th overall on MTEB(Multilingual, v2) **[excerpt]**. A secondary article citing the EmbeddingGemma 2 report gives MTEB(eng, v2) mean as: EmbeddingGemma 1 69.67, Qwen3-Embedding-0.6B 70.47, EmbeddingGemma 2 (744M, multimodal) 68.46 **[excerpt, secondhand]**. — [EmbeddingGemma paper arXiv 2509.20354](https://arxiv.org/html/2509.20354v3), [Google blog](https://developers.googleblog.com/en/introducing-embeddinggemma/), [fourweekmba summary](https://fourweekmba.com/ai-google-paper-embeddinggemma-2-trails-qwen-on-text-not-code/)
- EmbeddingGemma 2 (2026) is a 740M multimodal model, a different model from the 300M one. — [ai.google.dev docs](https://ai.google.dev/gemma/docs/embeddinggemma)

**BM25 baseline:**
- The BEIR paper's headline finding is that "BM25 remains a strong baseline for zero-shot text retrieval" across 18 datasets, and that many dense models underperformed it out of domain **[excerpt]**. — [BEIR, arXiv 2104.08663](https://arxiv.org/pdf/2104.08663v4)
- Kamalloo et al. warn that BEIR macro-averages over heterogeneous datasets are "difficult to interpret". — [Resources for Brewing BEIR, arXiv 2306.07471](https://arxiv.org/html/2306.07471v1)

**Specs [recalled, unverified this session; check the model cards]:**
- all-MiniLM-L6-v2: about 22.7M params, 384 dims, 256 word-piece max sequence (trained at 128), Apache-2.0. The quantized arm64 ONNX `model_qint8_arm64.onnx` is about 23 MB **[excerpt]**. — [ST repo ONNX dir](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2/tree/refs%2Fpr%2F92/onnx)
- bge-small-en-v1.5: about 33M params, 384 dims, 512 tokens, MIT. e5-small-v2 and multilingual-e5-small: 33M/118M params, 384 dims, 512 tokens, MIT. gte-small: about 33M, 384 dims, 512 tokens, MIT. EmbeddingGemma: 308M, 768 dims, 2048 tokens, Gemma license. Qwen3-Embedding-0.6B: 0.6B, up to 1024 dims, 32k context, Apache-2.0. nomic v1.5: 137M, Apache-2.0. jina-v3 is CC-BY-NC (non-commercial), which is a licensing problem for a shipped app. arctic-embed: Apache-2.0. potion: MIT.

### Inferences
- For filename/path search (5–15 token docs), the gap between static models and small BERTs may differ from the MTEB gap, because MTEB retrieval documents are paragraphs. No benchmark was found on short-label or filename retrieval.
- A tiered design is plausible: static model (potion) for instant as-you-type candidates, and a small transformer (bge-small/arctic-s/EmbeddingGemma) to rerank or re-embed the top-K.

### Gaps
- Exact MTEB(eng, v2) retrieval numbers for gte-small, mxbai-embed-xsmall-v1, jina-v2-small and EmbeddingGemma-300M. The leaderboard and model cards were not fetchable. The mxbai-xsmall card has per-dataset scores, but no average was retrieved.
- No BM25 average nDCG@10 figure was confirmed this session. The commonly quoted BEIR BM25 average of about 42–43 nDCG@10 was NOT verified.
- Static-vs-transformer speed with stated hardware was not found. The "500x" is an undated vendor claim against bge-base.

## Q2. Real single-query CPU latency and batch throughput

### Takeaway
Only scattered, non-controlled measurements were found. Small 384-dim BERTs (MiniLM, e5-small, bge-small) at int8 run at about 5–6 ms per short query on one CPU thread. Qwen3-Embedding-0.6B runs at about 30–65 ms per short query. Static models are effectively sub-millisecond, since they do a table lookup plus a mean, but no hardware-stated number was found. No rigorous published benchmark matches "laptop, batch=1, 5–15 tokens, ort". Plan to measure in-house.

### Cited findings
- multilingual-e5-small q8 (transformers.js, CPU, 1 thread): about 5 ms per query, about 45 ms per 100-word passage, about 19 ms per passage with 4 threads **[excerpt; hardware not in excerpt]**. — [natively GitHub issue #765](https://github.com/Natively-AI-assistant/natively-cluely-ai-assistant/issues/765) / [rocksoul research radar #86](https://github.com/bjo163/rocksoul/issues/86) (the excerpt did not make clear which of the two)
- Query latency p50/p95, third-party: all-MiniLM-L6-v2 6.2 ms p50, multilingual-e5-large 18.5 ms, Qwen3-Embedding-0.6B 32.0 / 37.6 ms **[excerpt; hardware unknown]**. — [General Compute blog](https://www.generalcompute.com/blog/embedding-model-benchmarks-speed-vs-quality-for-rag-retrieval)
- Qwen3-Embedding-0.6B under llama.cpp Q8_0 (GGUF about 639 MB): 16-token single-text p50 of 63.1 ms, vs 46.8 ms with another adapter **[excerpt; hardware unknown]**. — [escoffier-labs/brigade PR #2217](https://github.com/escoffier-labs/brigade/pull/2217)
- Qwen3 0.6B on 1 vCPU / 2 GB: p50 about 1.4 s (server load test), and it was OOM-killed at a 512 MB memory cap **[excerpt]**. — [brigade PR #2217](https://github.com/escoffier-labs/brigade/pull/2217)
- EmbeddingGemma: <15 ms for 256 input tokens on EdgeTPU (launch blog). Later docs say <22 ms on EdgeTPU. That is a mobile accelerator, not a laptop CPU **[excerpt]**. — [Google Developers blog](https://developers.googleblog.com/en/introducing-embeddinggemma/), [ai.google.dev](https://ai.google.dev/gemma/docs/embeddinggemma)
- FastEmbed 0.10 (Qdrant) vs Sentence-Transformers 6.3 across about 60 models on a 22-core Intel Xeon: batched 1.3x faster; single queries 2–3.8x faster **[excerpt]**. — [Qdrant blog fastembed 0.10](https://qdrant.tech/blog/fastembed-0.10.x/)
- Infinity benchmark, bge-small-en-v1.5 on CPU: fastembed (ONNX) about 126 s vs sentence-transformers (torch) about 257 s for the same workload, about 2x. Infinity is a competing library **[excerpt]**. — [Infinity benchmarking](https://michaelfeil.github.io/infinity/0.0.75/benchmarking)
- Neural Magic quantized bge-small with DeepSparse: 3x latency gain on a 10-core laptop, up to 5x on a 16-core AWS instance (vendor, relative only) **[excerpt]**. — [neuralmagic/bge-small-en-v1.5-quant](https://huggingface.co/neuralmagic/bge-small-en-v1.5-quant)
- Sentence-Transformers backends: ONNX gives "up to 1.4x–3x" speedup depending on precision. OpenVINO int8 static quantization (v3.3.0) processes 4.78x more texts/s on average with a 0.36% average accuracy drop. The arm64/avx2/avx512/avx512_vnni quantization configs gave roughly equivalent speedups on one CPU **[excerpt]**. — [sbert.net efficiency docs](https://sbert.net/docs/sentence_transformer/usage/efficiency.html), [tomaarsen HF post](https://huggingface.co/posts/tomaarsen/232920597638334)
- ONNX gains shrink at longer sequence lengths (forum report for bge-base). — [HF forum](https://discuss.huggingface.co/t/onnx-only-faster-at-lower-sequence-lengths/85654)
- A community ONNX conversion of MiniLM ran about 4x slower than expected, "no discernable reason why". Export settings matter **[excerpt]**. — [jpohhhh/MiniLM-L6-v2-optimum-embeddings](https://huggingface.co/jpohhhh/MiniLM-L6-v2-optimum-embeddings/raw/main/README.md)
- Unreliable sources, listed only for completeness: markaicode says FastEmbed does 26.3 vs 8.1 emb/s on m6i.large, and elsewhere claims "6x". The two claims conflict and the method is opaque. — [markaicode](https://markaicode.com/vs/fastembed-vs-hugging-face/)

### Inferences
- For as-you-type semantic search (a budget of about 16 ms per frame), only static models and int8 384-dim small BERTs (about 5 ms per short query) fit comfortably on the UI-adjacent path. 300M–600M models (30–65 ms) need debouncing, or should run only on pause or Enter.
- Query embedding is a single short sequence, so batch=1 latency is dominated by framework overhead and thread spin-up. Native ort in Rust should match or beat these Python/JS numbers. That is not measured.

### Gaps
- No published benchmark with an explicit laptop CPU (Apple M1/M2/M3, Intel AVX2/AVX-512 laptop) and batch=1, 5–15 tokens, ort or candle, for these models.
- No candle-specific embedding latency numbers were found.
- Intel's Optimum blog (bge small/base/large int8 vs fp32 latency tables) could not be fetched. Only its accuracy claim was retrieved (below).
- Cold-start load time and RAM footprint were found for almost no model. Only proxies exist: file sizes (MiniLM qint8 ONNX about 23 MB; Qwen3-0.6B Q8_0 GGUF about 639 MB) and the Qwen3 OOM at 512 MB. Static potion-base-8M is about 30 MB per the AlphaSignal headline **[excerpt]**.

## Q3. Accuracy cost of int8 quantization

### Takeaway
Int8 weight quantization of small embedding models typically costs <1–1.5% of retrieval quality. This is separate from int8 or binary *vector* quantization, covered in Q4.

### Cited findings
- Intel/Optimum: int8 BGE small/base/large show "less than 1% error rate" on reranking and "less than 1.55%" on retrieval vs fp32 **[excerpt]**. — [HF blog: CPU Optimized Embeddings with Optimum Intel and fastRAG (Mar 2024)](https://huggingface.co/blog/intel-fast-embedding)
- OpenVINO int8 static quantization in Sentence-Transformers: -0.36% average accuracy for 4.78x throughput **[excerpt]**. — [tomaarsen HF post](https://huggingface.co/posts/tomaarsen/232920597638334)
- EmbeddingGemma: its lead persists when weights are quantized "as low as 4-bit" **[excerpt]**. — [EmbeddingGemma paper](https://arxiv.org/html/2509.20354v2)

### Gaps
- No per-model int8 retrieval deltas for MiniLM, e5-small or arctic-xs.

## Q4. Matryoshka truncation, and Matryoshka plus binary/int vector quantization

### Takeaway
Truncating to 256 dims typically keeps about 98–99% of quality on models trained with MRL. Going to 128 keeps about 95%, and 64 keeps about 90%. Combining 256 dims with int8 or int4 vector quantization costs only about 1–2 points more, for 12–24x storage reduction. Binary plus MRL can still retain about 90% at about 1.5% of the original size.

### Cited findings
- **nomic-embed-text-v1.5**, MTEB v1 overall average by dim: 768 → 62.28; 512 → 61.96; 256 → 61.04; 128 → 59.34; 64 → 56.10. That is 99.5%, 98.0%, 95.3% and 90.1% of full. The model supports any dim from 64 to 768 plus binary. At 512 and 768 it beats OpenAI text-embedding-3-small **[excerpt]**. — [model card](https://huggingface.co/nomic-ai/nomic-embed-text-v1.5), [Nomic blog](https://www.nomic.ai/news/nomic-embed-matryoshka)
- In a Snowflake comparison, nomic v1.5 at 256 dims scores 50.8 on MTEB *retrieval* only. That is not comparable to the overall 61.04 **[excerpt]**. — [Snowflake blog](https://www.snowflake.com/en/engineering-blog/arctic-embed-m-v1-5-enterprise-retrieval)
- **arctic-embed-m-v1.5**, MTEB retrieval: 768d int8 → 55.1. 256d (int8) → 54.2, about 99%, at 256 bytes per vector. 256d int4 → 53.7, about 98%, at 128 bytes per vector, which is about 24x smaller than fp32 768d **[excerpt; the search summary flagged a possible baseline inconsistency in the table]**. — [Snowflake blog](https://www.snowflake.com/en/engineering-blog/arctic-embed-m-v1-5-enterprise-retrieval)
- **EmbeddingGemma-300M**: MRL to 512/256/128 from 768, with the loss applied to each prefix. The paper says its lead over other sub-500M models persists "even when truncating to as low as 128 dims" **[excerpt; per-dim numbers not retrieved]**. — [Google blog](https://developers.googleblog.com/en/introducing-embeddinggemma/), [Architecture & recipe blog](https://developers.googleblog.com/en/gemma-explained-embeddinggemma-architecture-and-recipe/), [paper](https://arxiv.org/html/2509.20354v2)
- **mxbai-embed-large-v1**: int8 vectors keep 97% of default performance at 25% of the size (from the HF/Mixedbread embedding-quantization comparison) **[excerpt]**. Binary MRL embeddings have been reported to retain 90.76% at 1.56% of the original size **[excerpt; blog]**. — [emschwartz "Binary vector embeddings are so cool" (gwern mirror)](https://gwern.net/doc/www/emschwartz.me/1b30ffe8489823187da01e9caed63dbdb81a491b.html)
- Combining dimension reduction and quantization compresses much more strongly than either alone (2026 study). — [arXiv 2510.19340](https://arxiv.org/html/2510.19340v1)
- Voyage/MongoDB docs describe MRL dims combined with int8/binary output (vendor docs, no numbers retrieved). — [MongoDB Voyage tutorial](https://www.mongodb.com/docs/voyageai/tutorials/dimensions-and-quantization/)
- Static models: MinishLab's v2 table evaluates all static models at 256 dims, and static-retrieval-mrl-en-v1 is MRL-trained. — [results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)

### Inferences
- At 1M files, 256-dim int8 vectors take about 256 MB and binary 256-dim about 32 MB. Brute-force Hamming over 32 MB is single-digit ms with SIMD. This is arithmetic, not a measured benchmark.

### Gaps
- No OpenAI text-embedding-3 truncation table was retrieved. EmbeddingGemma per-dim scores and Qwen3-0.6B MRL retention were not retrieved either.

## Q5. Multilingual (CJK, etc.) filenames

### Takeaway
English-only small models (MiniLM, bge-small-en, arctic-xs/s, potion-*-en) will handle CJK filenames poorly. Multilingual-capable options are multilingual-e5-small (118M, mostly vocab), EmbeddingGemma-300M, Qwen3-Embedding-0.6B and nomic v2 MoE. The cost is a 3–20x bigger model and/or 5–10x latency.

### Cited findings
- EmbeddingGemma: the highest-ranking open multilingual model under 500M on MTEB, and 8th overall on MTEB(Multilingual, v2), 17 places above the next sub-500M model **[excerpt]**. — [Google blog](https://developers.googleblog.com/en/introducing-embeddinggemma/), [paper](https://arxiv.org/html/2509.20354v2)
- Qwen3-Embedding-0.6B: MMTEB 64.33, CMTEB (Chinese) 66.33, MMTEB-R 64.64 **[excerpt]**. — [arXiv 2506.05176](https://arxiv.org/pdf/2506.05176)
- nomic-embed-text-v2-moe: MIRACL (multilingual retrieval) 65.80 with 305M active params. jina-v3: 61.20 **[excerpt]**. — [arXiv 2502.07972](https://arxiv.org/html/2502.07972v1)
- multilingual-e5-small q8: about 5 ms per query on 1 CPU thread (transformers.js) **[excerpt]**. — [GitHub issue #765](https://github.com/Natively-AI-assistant/natively-cluely-ai-assistant/issues/765)
- A blog on "Bekko Embedding: how small can a multilingual retrieval model be?" exists; it was not read. — [HF blog](https://huggingface.co/blog/hotchpotch/bekko-embedding)

### Gaps
- No filename-specific multilingual evaluation was found. No multilingual static (potion-multilingual) retrieval scores were retrieved.

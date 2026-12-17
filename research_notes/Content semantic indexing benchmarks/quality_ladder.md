# Content embedding quality ladder (L0–L7), measured locally

Offline Phase 3 research. Nothing here touches Filex code. Every number below was measured in this session by the scripts in `/tmp/claude-0/s/345747036881/scratchpad/content-bench/quality/code/`. Raw tables are in `results_{scifact,scifact_sub,squad_dev,personal}.md`, `extra.log`, `cost.json` and `encode*.log` in that directory. Nothing in this file is quoted from the web.

## What was run, on what, with which weights

### Takeaway
I got real weights for all-MiniLM-L6-v2 (fp32 ONNX) and BAAI bge-small-en-v1.5 (fp32 safetensors, which I exported to ONNX), plus a vendor int8 bge graph. I built int8 versions of both models myself. I distilled static (model2vec-style) models from both teachers, and that distillation reproduces official `model2vec.distill`. Datasets:
- **SciFact:** real BEIR set.
- **SQuAD v1.1 dev:** used as paragraph retrieval.
- **Personal docs:** a set I labelled myself, so it is weaker evidence.

### Cited Findings (all are my own measurements or artefacts; sources are the download URLs)

**Hardware.** Cloud VM with 4 vCPUs, "Intel(R) Xeon(R) Processor @ 2.30GHz", 1 thread per core, AVX2 (the AVX-512/VNNI flags were not checked), 15 GB RAM, no GPU. Software: onnxruntime 1.29.0 (CPUExecutionProvider), numpy 2.5.3, Python 3.13.
- **Contention:** a sibling benchmark process (`embed_bench.py`) was running on the same 4 vCPUs during most measurements. Treat every throughput and latency number as a pessimistic, noisy lower bound. Quality numbers are unaffected.

**Weights obtained** (Hugging Face is blocked by the proxy):

| Model | Source | Status |
|---|---|---|
| all-MiniLM-L6-v2 fp32 ONNX + tokenizer | Chroma's `https://chroma-onnx-models.s3.amazonaws.com/all-MiniLM-L6-v2/onnx.tar.gz` | Real, worked first try |
| bge-small-en-v1.5 fp32 `model.safetensors` + tokenizer | Docker Hub `semitechnologies/transformers-inference:baai-bge-small-en-v1.5-latest` (amd64), pulled layer by layer with the registry HTTP API | Real |
| bge-small ONNX fp32 | My export of the safetensors, via torch 2.15 from PyPI, `torch.onnx.export`, eager attention | Parity vs torch: cosine 0.99999998 / 1.0 on test strings |
| bge-small int8 ("vendor") | Same image family, tag `baai-bge-small-en-v1.5-onnx-latest`: `model_quantized.onnx`, optimum dynamic QUInt8 for AVX2 | Real, used only for the throughput comparison |
| MiniLM int8 and bge int8 (mine) | `onnxruntime.quantization.quantize_dynamic`, QInt8 weights | 22.9 MB and 33.7 MB |

Other sources:
- `download.pytorch.org`, zenodo, the UKP/TU Darmstadt BEIR mirror, uni-heidelberg (NFCorpus) and the MS MARCO blob host were all **blocked**.
- GitHub repo archives and the API returned 403 for arbitrary repos. Only `raw.githubusercontent.com` worked, so no NFCorpus/FiQA/ArguAna copy could be found.

**Static (L1) distillation.** I re-implemented `model2vec.distill` on ONNX:
1. Feed every vocab id as `[CLS] id [SEP]`.
2. Mean-pool the 3 output positions.
3. Optionally apply PCA (model2vec's own eigh PCA).
4. Weight the rows by Zipf/SIF (coef 1e-4).
5. Inference is the L2-normalised mean of token rows, with no special tokens.

This takes 13 s (MiniLM) and 15 s (bge) for 30,522 tokens. Cross-check against the official `model2vec[distill]` 0.13 on bge (pca=None, run through torch, 82 s): cosine between my vectors and the official ones on 3 test sentences was 0.9998, 0.9989 and 0.9957. The small gap comes from the official version dropping 997 `[unused]` tokens. I also ran a variant that uses CLS pooling in the token pass, for bge (which is CLS-pooled).

**Datasets**

| Set | Source | Corpus | Queries | Notes |
|---|---|---|---|---|
| SciFact full | `https://scifact.s3-us-west-2.amazonaws.com/release/latest/data.tar.gz` | 5,183 abstracts (title+abstract), 9,356 chunks | 300 dev claims (= BEIR test) | Qrels = `cited_doc_ids`. Only BM25 and static were run on the full corpus, as a calibration check. |
| SciFact-sub | Subsample of the above | 2,000 docs (all relevant docs for test+tune + 1,300 random distractors), 3,673 chunks | 300 test; 300 train claims for tuning | Main SciFact set. The subsampling inflates absolute scores (BM25 0.755 vs 0.684 on full). |
| SQuAD-dev | `https://raw.githubusercontent.com/rajpurkar/SQuAD-explorer/master/dataset/dev-v1.1.json` | 2,067 paragraphs, 2,239 chunks | 500 random questions; 300 others for tuning | The questions are written from the paragraph, so they are lexically very close to it, which favours BM25. |
| Personal (author-labelled) | Licence texts, man pages and PyPI READMEs from the container (`/usr/share/common-licenses`, `/usr/share/man/man1`, site-packages `METADATA`) | 95 docs, capped at 40×256 tokens, 1,450 chunks | 92 queries I wrote as vague paraphrases | Every query's target was checked by an evidence string; 22 targets sit beyond the first chunk. With only 95 docs, R@100 is trivially 1.0. Weakest evidence. |

- **Not done:** the SQuAD article-level set was built (490 articles, 12.7k chunks) but not encoded, because of the CPU budget.

**Chunking and scoring.** Chunks are 256 BERT-uncased wordpieces with no overlap. Doc score = MaxP (max over chunks). The query prefix is the bge instruction for bge and none for MiniLM. BM25 is `bm25s` 0.3.17 with English stopwords and the PyStemmer stemmer. Metrics are binary-relevance nDCG@10 / Recall@10 / Recall@100 at doc level.

## Results table (nDCG@10 / R@10 / R@100)

### Takeaway
- **Best single rung:** BM25 + bge-small via a convex combination. It is first or tied on every set.
- **Static embeddings alone:** 30–40% below the transformers on nDCG@10.
- **Hybridising static with BM25:** BM25 + static is close to BM25 alone, and only beats it on 1 of 3 sets.
- **Binary quantisation:** Hamming over sign bits plus a float rescore of the top 500 recovers ≥0.99 of the exact top-10.
- **Lazy upgrade from static and asymmetric static↔transformer:** both fail.

### Cited Findings

**Calibration, full SciFact (5,183 docs).**
- BM25 0.684 / 0.813 / 0.905. This is in line with the commonly reported BEIR SciFact BM25 of about 0.665–0.69 (not re-verified online in this session).
- Static, MiniLM teacher: PCA256 0.410, no-PCA 0.421 / R@100 0.806.
- Static, bge teacher: PCA256 0.420, no-PCA 0.432 / R@100 0.770, PCA128 0.365, PCA64 0.295.

**Main table**

| Rung | SciFact-sub (2k docs) | SQuAD-dev (2,067 paras) | Personal (95 docs, author-labelled) |
|---|---|---|---|
| L0 BM25 | 0.755 / 0.853 / 0.945 | **0.869** / 0.952 / 0.992 | 0.852 / 0.967 / 1.0 |
| L1 static MiniLM PCA256 (default) | 0.503 / 0.627 / 0.834 | 0.620 / 0.766 / 0.912 | 0.555 / 0.761 |
| L1 static MiniLM no-PCA (384d) | 0.509 / 0.628 / 0.858 | 0.629 / 0.772 / 0.904 | 0.540 / 0.728 |
| L1 static MiniLM PCA128 / PCA64 | 0.446 / 0.343 | 0.586 / 0.491 | 0.492 / 0.395 |
| L1 static bge PCA256 | 0.512 / 0.657 / 0.836 | 0.591 / 0.738 / 0.906 | 0.575 / 0.804 |
| L1 static bge no-PCA | 0.526 / 0.662 / 0.845 | 0.601 / 0.750 / 0.900 | 0.598 / 0.815 |
| L1 static bge PCA128 / PCA64 | 0.456 / 0.377 | 0.566 / 0.492 | 0.556 / 0.460 |
| L1 static bge, CLS-pooled token pass, no-PCA | 0.508 | 0.589 | 0.554 |
| L2 MiniLM fp32 | 0.738 / 0.849 / 0.962 | 0.805 / 0.926 / 0.982 | 0.846 / 0.989 |
| L2 MiniLM int8 | 0.728 / 0.849 / 0.968 | 0.796 / 0.920 / 0.980 | 0.821 / 0.967 |
| L2 bge-small fp32 | 0.786 / 0.876 / 0.977 | 0.852 / 0.950 / 0.990 | 0.875 / 0.967 |
| L2 bge-small int8 | 0.769 / 0.859 / 0.972 | 0.832 / 0.934 / 0.988 | 0.812 / 0.957 |
| int8 top-10 overlap with fp32 (MiniLM, bge) | 0.784, 0.775 | 0.833, 0.828 | 0.845, 0.782 |
| L3 RRF(BM25, MiniLM) k=60 | 0.776 / 0.875 / 0.985 | 0.869 / 0.972 / 0.998 | 0.890 / 0.989 |
| L3 convex MiniLM (α tuned) | 0.802 (α=.5) / 0.892 / 0.983 | 0.900 (α=.5) / 0.972 / 0.998 | 0.890 (α=.5 from SciFact) |
| L3 RRF(BM25, bge) | 0.795 / 0.888 / 0.990 | 0.889 / 0.978 / 0.998 | 0.889 / 0.978 |
| **L3 convex bge (α tuned)** | **0.805** (α=.7) / 0.884 / 0.993 | **0.916** (α=.5) / 0.978 / 0.998 | **0.898** (α=.7 from SciFact) |
| L3 convex bge-int8 | 0.801 / 0.879 / 0.992 | 0.908 / 0.972 / 0.998 | 0.887 / 0.967 |
| L3 RRF(BM25, static bge256) | 0.666 / 0.808 / 0.958 | 0.746 / 0.890 / 0.988 | 0.745 / 0.924 |
| L3 convex static bge256 | 0.743 (α=.4) / 0.849 / 0.962 | 0.873 (α=.2) / 0.960 / 0.992 | 0.876 / 0.978 |
| L3 convex static MiniLM256 | 0.767 (α=.2) / 0.872 / 0.962 | 0.873 (α=.1) / 0.954 / 0.992 | 0.870 / 0.978 |
| L3 on full SciFact: convex static bge256 / MiniLM256 | 0.687 (α=.2) / 0.682 (α=.1) vs BM25 0.684 | | |

How α was tuned: a grid over 0..1 in steps of 0.1, optimising nDCG@10 on the tune split, with per-query min-max normalisation over the top 1000 of each list. The personal set has no tune split, so it reused SciFact-sub's α.

**L4 lazy upgrade.** The first stage returns the top-K chunks; only those are rescored with the transformer, then aggregated with MaxP (other docs keep their first-stage order). Results are nDCG@10 for K = 20 / 50 / 100:

| First stage → rescorer | SciFact-sub | SQuAD-dev | Personal |
|---|---|---|---|
| BM25 → MiniLM | 0.755 / 0.753 / 0.749 | 0.836 / 0.824 / 0.821 | 0.873 / 0.866 / 0.855 |
| BM25 → bge | 0.788 / 0.792 / 0.791 | 0.871 / 0.864 / 0.864 | 0.863 / 0.877 / 0.874 |
| static bge256 → bge | 0.650 / 0.696 / 0.712 | 0.746 / 0.790 / 0.810 | 0.712 / 0.798 / 0.827 |
| static MiniLM256 → bge | 0.636 / 0.687 / 0.721 | 0.750 / 0.792 / 0.810 | — |
| static no-PCA (same teacher) → bge | 0.662 / 0.700 / 0.720 | 0.752 / 0.784 / 0.804 | 0.731 / 0.783 / 0.818 |
| static → MiniLM, K=100 | 0.680–0.698 | 0.770–0.779 | 0.824 |

What limits the static first stage:
- Its R@100 caps recall: 0.836 on SciFact-sub and 0.906 on SQuAD.
- Even K=100 stays well below full bge (0.786 and 0.852).
- K=100 also costs 100 chunk encodings per query: about 4–7 s with bge fp32 on this CPU.

**L5 asymmetric** (static no-PCA docs, transformer query; then the reverse):

| Configuration | SciFact-sub | SQuAD-dev | Personal |
|---|---|---|---|
| Docs = static MiniLM, query = MiniLM | 0.134 | 0.473 | 0.595 |
| Reverse | 0.000 | 0.072 | 0.376 |
| Docs = static bge (mean), query = bge | 0.386 | 0.519 | 0.481 |
| Reverse | 0.000 | 0.052 | 0.227 |
| Docs = static bge (CLS), query = bge | 0.359 | 0.485 | 0.455 |
| Reverse | 0.001 | 0.039 | 0.148 |
| L5b: least-squares linear map static→teacher space, fit on 500 sampled chunks; docs mapped, transformer query (MiniLM / bge) | 0.358 / 0.273 | 0.488 / 0.393 | 0.765 / 0.748 |

- Every asymmetric variant is worse than plain symmetric static (0.50–0.63), apart from L5b with the MiniLM teacher on the personal set: 0.765 vs 0.555.

**L6 binary sign-bit quantisation** (chunk vectors 384 bits = 48 B). Each cell shows nDCG@10 and, in brackets, the recall of the exact float top-10 docs:

| Model, set | Hamming only | top-100 → float | top-500 → float | top-500 → int8 | top-2000 → float |
|---|---|---|---|---|---|
| MiniLM SciFact-sub | 0.673 | 0.737 [0.957] | 0.738 [0.998] | [0.995] | [1.000] |
| bge SciFact-sub | 0.687 | 0.778 [0.870] | 0.785 [0.990] | 0.786 [0.973] | 0.786 [1.000] |
| MiniLM SQuAD | 0.737 | 0.805 [0.987] | [1.000] | [0.996] | [1.000] |
| bge SQuAD | 0.755 | 0.849 [0.956] | 0.852 [0.999] | [0.987] | [1.000] |
| MiniLM personal | 0.774 | [0.961] | [1.000] | [0.999] | [1.000] |
| bge personal | 0.824 | [0.887] | [0.999] | [0.989] | [1.000] |

- The int8 rescore is per-vector symmetric int8 docs × float query.
- The rescore pool is at chunk level. The corpora are small (1.4k–3.7k chunks), so top-2000 is close to exhaustive.

**L7 "embed less"** (FirstP = first 256-token chunk only, vs MaxP over all chunks):

| Set | Embedding work saved | Results |
|---|---|---|
| SciFact-sub | 46% | MiniLM 0.733 vs 0.738; bge 0.776 vs 0.786; bge-int8 0.763 vs 0.769 |
| SQuAD | 8% (paragraphs are short) | Unchanged: bge 0.851 vs 0.852 |
| Personal (long docs) | 93% | MiniLM 0.813 vs 0.846; bge 0.786 vs 0.875; title + first chunk: MiniLM 0.814, bge 0.797 |

Personal set, split by where the answer lives:
- **Evidence in the first chunk (n=70):** FirstP is equal or better. MiniLM 0.895 vs 0.828; bge 0.873 vs 0.861.
- **Evidence deeper (n=22):** FirstP collapses. MiniLM 0.550 vs 0.905; bge 0.509 vs 0.920; R@10 0.73–0.77 vs 1.0.

**Cost** (`cost.py` on 128 full-length 256-token SciFact chunks, batch 32, under the sibling contention noted above):

| Encoder | 1 thread (chunks/s) | 4 threads (chunks/s) |
|---|---|---|
| MiniLM fp32 | 12.5 | 22.2 |
| MiniLM int8 | 22.7 | 40.2 |
| bge-small fp32 | 5.8 | 13.7 |
| bge-small int8 (mine, QInt8) | 12.3 | 41.9 |
| bge-small int8 (Weaviate's optimum QUInt8 graph) | 6.1 | 21.8 |
| Static (single-threaded Python: tokenize + gather + mean) | 5,700–7,300 | — |

- **Static:** HF tokenisation alone runs at about 9,500 chunks/s, so for static the tokenizer is the cost.
- **Full-corpus encode times in `encode.log`** (4 threads, contended):

  | Corpus | Model | chunks/s |
  |---|---|---|
  | SciFact-sub | MiniLM fp32 | 26.8 |
  | SciFact-sub | MiniLM int8 | 51.2 |
  | SciFact-sub | bge fp32 | 18.1 |
  | SciFact-sub | bge int8 | 23.2 |
  | SQuAD (avg ~150 tokens) | MiniLM fp32 | 90 |
  | SQuAD (avg ~150 tokens) | MiniLM int8 | 184 |
  | SQuAD (avg ~150 tokens) | bge fp32 | 46 |
  | SQuAD (avg ~150 tokens) | bge int8 | 108 |

**Latency** (4 threads, contended):

| Step | Model | Median | p90 |
|---|---|---|---|
| Query encode | MiniLM fp32 | 2.8 ms | 7.2 ms |
| Query encode | MiniLM int8 | 2.1 ms | — |
| Query encode | bge fp32 (includes the ~10-token instruction prefix) | 17.3 ms | 22.0 ms |
| Query encode | bge int8 | 5.0 ms | — |
| Query encode | static | 0.033 ms | — |

Brute-force top-k over random 384-d vectors (numpy):

| Chunks | float32 dot | numpy Hamming |
|---|---|---|
| 10k | 2.2 ms | 1.8 ms |
| 100k | 11.4 ms | 21.2 ms |
| 1M | 76 ms | 155 ms |

The Hamming path uses a table-lookup popcount, not SIMD; a Rust SIMD popcount would be far faster, but I did not measure that.

### Inferences
- **The cheap win is hybrid:** BM25 plus a small transformer with a tuned convex combination gave the best nDCG@10 on all three sets.
  - Gains over the best single method: +0.019 (SciFact-sub), +0.047 (SQuAD), +0.023 (personal).
  - Convex beat RRF(k=60) every time, by 0.01–0.03, but it needs α tuned. α depended on the dataset (0.5–0.7 for bge).
- **Static embeddings are not a substitute for a transformer on content.** They reach about 65–75% of the transformer's nDCG@10.
  - Fused with BM25 they only roughly match BM25 alone: full SciFact 0.687 vs 0.684, SQuAD 0.873 vs 0.869, SciFact-sub 0.767 vs 0.755.
  - So a static vector index probably adds little over BM25. Its value would be in paraphrase-heavy queries, which these sets under-represent.
  - On the vaguest set (personal), static + BM25 was 0.876 vs BM25 0.852.
- **For static distillation, skip PCA or keep at least 256 dims.** No-PCA was +0.01 over PCA256 in 5 of 6 cases (the exception was personal with the MiniLM teacher). Going down to 128 or 64 dims costs 0.03–0.16 nDCG.
- **The bge teacher made a slightly better static model than MiniLM on SciFact and personal, and a slightly worse one on SQuAD.**
- **The lazy upgrade only works from BM25, where it is roughly equivalent to the hybrid:**
  - BM25 top-20 to 50 chunks rescored by bge gave 0.788–0.792 on SciFact-sub, vs hybrid 0.805.
  - From a static first stage it is bounded by static's poor recall.
  - It also moves transformer cost onto the query path: K chunk encodings per query, about 1–7 s on this CPU. That conflicts with "near instant" unless the candidates are already embedded.
- **Asymmetric static-docs / transformer-query (L5) does not work.** Static vectors live in a skewed, contextless region of the teacher's space.
  - Even a fitted linear map recovered only part of the gap, and that recovery was inconsistent.
  - The reverse direction (static query) is near zero.
  - Do not plan an architecture around "index with static, query with transformer".
- **Binary sign-bit storage (32× smaller than float32) plus rescoring of the top 500 chunks is essentially lossless** (≥0.99 recall of the exact top-10 with a float rescore).
  - Top-100 is not enough for bge: 0.87–0.96.
  - Rescoring against int8 docs instead of float costs another 0.01–0.02 of top-10 recall.
- **Dynamic int8 ONNX is a real quality hit, not free:**
  - Top-10 overlap with fp32 is only 0.78–0.85.
  - nDCG drops 0.01–0.02 on the BEIR-like sets and 0.06 for bge on personal.
  - The speed-up was 1.8–3× here.
  - My `quantize_dynamic` QInt8 graph was about 2× faster than the optimum QUInt8 graph shipped in the Weaviate image (bge at 4 threads: 41.9 vs 21.8 chunks/s, under contention).
- **"Embed less" is the big cost lever for long files, with a precise failure mode.**
  - First-chunk-only saved 93% of embedding work on the long-doc set and kept quality on queries about what a document is.
  - It loses about 40 nDCG points on queries about content deep in a file.
  - A hybrid of FirstP embeddings + BM25 over all text plausibly covers both cases. That is an inference; the combination was not run.
- **Throughput sets the budget.** bge-small fp32 encodes about 14–18 256-token chunks/s and MiniLM int8 about 40–50 on 4 contended vCPUs. So 100k chunks (roughly a few thousand documents' worth of text) is about 35–120 minutes of full-CPU background work. This is why FirstP, int8 and BM25-first matter.

### Gaps
- **No second standard BEIR set.** NFCorpus, FiQA, ArguAna, TREC-COVID and SciDocs mirrors were all on blocked hosts (UKP, zenodo, uni-heidelberg, HF; GitHub archives were 403). SQuAD-as-retrieval is lexically biased toward BM25, and the personal set is small and labelled by me.
- **SciFact transformer numbers come from a 2,000-doc subsample.** Absolute values are inflated (BM25 0.755 vs 0.684 on full); compare rungs only relatively.
- **Throughput and latency were measured with another benchmark process competing for the same 4 vCPUs.**
  - They are lower bounds, not clean numbers.
  - Scaling from 1 to 4 threads was poor (1.8× for MiniLM), consistent with that contention.
- **Not run:**
  - The SQuAD article-level L7 set (built, not encoded) and a "first 2 chunks" FirstP variant.
  - FirstP + BM25 hybrid.
  - Static first-stage at larger K (200–1000).
  - Statistical significance tests: with 300–500 queries, differences under about 0.01–0.015 nDCG should be treated as noise.
- **Not verified:** Snowflake arctic-embed images (tags exist on the same Docker Hub repo, not pulled), npm-vendored ONNX models, and `potion`-style pre-trained static models (Hugging Face only).

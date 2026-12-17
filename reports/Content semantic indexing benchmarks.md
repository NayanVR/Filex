# Hybrid BM25 plus first-chunk transformer wins

The cheapest content-search design that holds up in these benchmarks puts BM25 over all extracted text and a small int8 transformer (bge-small class) over each document's first chunk, fuses the two with a tuned convex combination, and stores vectors as sign bits that are rescored from the top 500. On three test sets, BM25 fused with bge-small was the best or tied-best rung every time: **nDCG@10 0.805 on a SciFact subsample, 0.916 on SQuAD paragraphs and 0.898 on a small hand-labelled "personal" set**. Static (model2vec-style) embeddings were **30–40% worse than transformers** on their own and added almost nothing on top of BM25. Of the six proposed innovations, two worked with numbers behind them. Content-defined chunking cut re-embedding per real revision from **66% to 31%** of chunks. Embedding only the first chunk saved **46–93%** of embedding work, with one sharp failure mode: queries about content deep in a file. Two failed outright: tiered static-to-transformer lazy upgrade and asymmetric static-document/transformer-query encoding. Two remain unproven because their key inputs are placeholders or were never measured: provenance filtering and opportunistic scheduling. All numbers come from one 4-vCPU cloud server with noisy neighbours and no power counters, and Hugging Face was blocked for the whole session. Treat costs as server-class proxies, energy as arithmetic and the provenance and dedup savings as assumptions. Under those assumptions, a heavy user's 300K candidate documents fall from **about 98 CPU-hours** (12-layer fp32 on every chunk) to **about 1.8 CPU-hours**. This is Phase 3 research under `CLAUDE.md`, so none of it should be built yet.

**How to read the numbers.** Each figure is labelled by the kind of evidence behind it.

| Label | Meaning |
|---|---|
| **measured** | Run in this session on the shared 4-vCPU VM (Xeon @ 2.30 GHz under KVM, 15 GB RAM, no GPU). Quality numbers are unaffected by load. Throughput numbers are server-class and partly contended |
| **proxy** | Measured, but on a stand-in. Examples: a 12-layer graph built by duplicating MiniLM's layers (correct FLOPs, meaningless outputs), and a random-weight static table (correct speed, no quality) |
| **placeholder** | An assumed input to the cost model: provenance keep-fraction 25%, dedup 15%, 10 KB of text per document |
| **assumed** | Energy at 5–10 W per busy core. The VM exposes no RAPL counters, so no energy was measured |
| **literature** | Published figures. Several came only from search snippets, because arxiv.org, usenix.org and huggingface.co were unreachable |

## Recommended architecture: lexical everywhere, transformer where it pays

The benchmarks point to one pipeline, ordered from cheapest to most expensive work. It reuses the daemon's existing path and metadata index instead of re-walking the disk. The census walk alone took **68.5 s on a cold cache** for 430K files in pure Python ([corpus census](../research_notes/Content%20semantic%20indexing%20benchmarks/corpus_census.md)).

| Stage | Choice | Evidence |
|---|---|---|
| 1. Select | Path-rule provenance filter (packages, system, caches, VCS, build output, per-OS app-data folders) | About 3 s warm over 481K files. Removed 99.9% of text-bearing files on a dev container. **Real-user keep-fraction unmeasured** |
| 2. Extract | pdfium (BSD/Apache) for PDF, a raw zip+XML parser for OOXML, no OCR | 0.9–1.2 ms/page and 0.04–6 ms per Office file, measured |
| 3. Chunk | CDC-anchored cuts snapped to paragraph breaks, hashed per chunk | 862 MB/s in Rust. 31% re-embed per real revision, against 66% for fixed-size chunks |
| 4. Lexical | BM25 over **all** extracted text | Best single rung on SQuAD. Indexing cost **not measured** |
| 5. Dense, first pass | int8 bge-small-class model on the first chunk (FirstP), 1-thread worker at batch size 1 | Saves 46–93% of embedding work |
| 6. Dense, backlog | Remaining chunks embedded later at background QoS | Recovers deep-content queries. Scheduling benefit unmeasured |
| 7. Store and query | Sign-bit codes; Hamming top-500 rescored with the float query; convex fusion with BM25 | ≥0.99 recall of the exact top-10 |

The design drops several things the original proposals assumed. There is no static dense tier for content, no query-time document encoding and no cross-space scoring. Fusion weight α has to be tuned on Filex's own query data, because the best α moved between 0.5 and 0.7 across sets ([quality ladder](../research_notes/Content%20semantic%20indexing%20benchmarks/quality_ladder.md)). Combining FirstP embeddings with BM25 over the full text is the step that should cover deep-content queries. **That exact combination was not run**, so it is the first experiment to do.

## Quality ladder: BM25 plus a small transformer beats every cheap shortcut

The quality runs used real weights fetched around the Hugging Face block. all-MiniLM-L6-v2 ONNX came from Chroma's S3 bucket. bge-small-en-v1.5 safetensors were pulled layer by layer from a Weaviate Docker Hub image and exported to ONNX, with cosine parity of 0.99999998 against torch. A re-implementation of `model2vec.distill` matched the official package at cosine 0.996–0.9998 ([quality ladder](../research_notes/Content%20semantic%20indexing%20benchmarks/quality_ladder.md)).

Three datasets were used. SciFact-sub is 2,000 docs subsampled from BEIR SciFact; the subsampling inflates absolute scores (BM25 0.755 vs 0.684 on the full set), so compare rungs, not absolutes. SQuAD-dev is 2,067 paragraphs; its questions are written from the passage, which favours BM25. The personal set is 95 long documents (licences, man pages, READMEs) with 92 vague queries that one author wrote and labelled. It is the closest to Filex's use case and the weakest evidence. Chunks were 256 wordpieces, and document scores used MaxP.

**Table 1. nDCG@10 per rung (measured)**

| Rung | SciFact-sub | SQuAD-dev | Personal (95 docs) |
|---|---|---|---|
| L0 BM25 | 0.755 | 0.869 | 0.852 |
| L1 static, MiniLM teacher, PCA256 | 0.503 | 0.620 | 0.555 |
| L1 static, bge teacher, no PCA (best static) | 0.526 | 0.601 | 0.598 |
| L1 static, bge teacher, PCA64 | 0.377 | 0.492 | 0.460 |
| L2 MiniLM fp32 / int8 | 0.738 / 0.728 | 0.805 / 0.796 | 0.846 / 0.821 |
| L2 bge-small fp32 / int8 | 0.786 / 0.769 | 0.852 / 0.832 | 0.875 / 0.812 |
| L3 RRF(BM25, bge), k=60 | 0.795 | 0.889 | 0.889 |
| **L3 convex BM25 + bge fp32** | **0.805** | **0.916** | **0.898** |
| L3 convex BM25 + bge int8 | 0.801 | 0.908 | 0.887 |
| L3 convex BM25 + static MiniLM256 | 0.767 | 0.873 | 0.870 |
| L4 lazy upgrade BM25 → bge, K=20/50 | 0.788 / 0.792 | 0.871 / 0.864 | 0.863 / 0.877 |
| L4 lazy upgrade static → bge, K=100 | 0.712 | 0.810 | 0.827 |
| L5 asymmetric: static bge docs, bge query | 0.386 | 0.519 | 0.481 |
| L6 bge binary, Hamming only / top-500 float rescore | 0.687 / 0.785 | 0.755 / 0.852 | 0.824 / — |
| L7 FirstP bge (first chunk only) | 0.776 | 0.851 | 0.786 |

Source: [quality ladder](../research_notes/Content%20semantic%20indexing%20benchmarks/quality_ladder.md). With 300–500 queries per set, differences under about 0.01–0.015 are noise. No significance tests were run.

Three results shape the architecture. First, **fusion is the real win**. Convex fusion beat the best single method by +0.019, +0.047 and +0.023, and beat RRF by 0.01–0.03 every time. Second, **int8 costs little once fused**. On its own, bge int8 lost 0.06 nDCG on the personal set, and its top-10 overlapped fp32's only 0.78–0.85. Inside the hybrid the loss shrank to about 0.01. Third, **sign-bit storage is safe with a deep enough rescore pool**. Hamming top-500 rescored in float recovered ≥0.99 of the exact top-10. Top-100 was not enough for bge (0.87–0.96). This matches the earlier filename study's finding that 384-bit codes need a deep rescore pool.

The local static-vs-transformer gap is wider than the literature's. On MTEB retrieval, Minish Lab's own table puts potion and static-retrieval-mrl about 9–11 points below all-MiniLM-L6-v2, and blink-8M about 4 points below ([model2vec results](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)). Hugging Face's NanoBEIR comparison has static-retrieval-mrl at 0.503 vs MiniLM 0.562 and bge-base 0.638 ([HF static embeddings post](https://raw.githubusercontent.com/huggingface/blog/main/static-embeddings.md)). Locally, untuned distilled static models trailed their own teachers by 0.23–0.27 on SciFact-sub. The difference is plausibly that the published models are retrieval-tuned after distillation, while the local ones are raw distillations. Retrieval-tuned weights (potion-retrieval, blink) could not be downloaded, so the gap for the best available static models on long chunks is untested. Even Minish's own page shows blink-8M (37.7) losing to BM25 (41.3) on BEIR-15, while their sparse static model "shimmer" scores 43.0 ([model2vec results](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)). That makes static-sparse, not static-dense, the cheap tier worth testing next.

## Six innovations: two worked, two failed, two unproven

**Table 2. Verdict per innovation**

| # | Innovation | Verdict | Key numbers |
|---|---|---|---|
| 1 | Provenance filtering | **Unproven on real users**; decisive on a dev machine | 99.9% of 300,092 text-bearing files (4.67 GB) filtered out on the container; 276 files (4.2 MB) kept. The 25% keep-fraction for real users is a **placeholder** |
| 2 | FastCDC plus chunk-hash dedup | **Worked for incremental cost; initial-index dedup unproven** | Re-embed per revision 30.6% (CDC) vs 66.0% (fixed). Small edits touch 1.11–1.25 chunks vs 5.99–6.31. Initial dedup of 15% is a **placeholder** |
| 3 | Tiered static → transformer, lazy query-time upgrade | **Failed** | Static first stage at K=100 reached 0.712 vs full bge 0.786 (SciFact-sub). Query-time cost was about 4–7 s per query |
| 4 | Asymmetric: static docs, transformer queries | **Failed** | 0.134–0.595 vs 0.50–0.63 for plain static. Reverse direction 0.000–0.376 |
| 5 | Embed less (FirstP) | **Worked, with a known failure mode** | Saved 46–93% of work. Quality held when the evidence was in chunk 1 (bge 0.873 vs 0.861) and collapsed when it was deeper (0.509 vs 0.920) |
| 6 | Opportunistic scheduling | **Unproven** (not measured) | Literature only: EcoQoS up to 90% lower CPU power, less than half the CPU energy per task (vendor claim) |

### Provenance filtering is the biggest lever, but its size is a guess

On the dev container, path rules classified 300,092 text-bearing files. Node packages made up 109,890, system files 80,045, Python packages 63,361 and Rust toolchain files 28,932. Only **276 user-candidate files** remained, about 0.09% ([pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md)). Indexing everything would have meant about 3.2M chunks and about 32 CPU-hours with MiniLM int8. The user part was about 100 CPU-seconds. The result is circular, though: the rules were refined by inspecting this machine, and before the tooling and corpus rules were added the "user" class held 13,408 files (4.5%).

For real PCs, the only population data is old. Agrawal et al. found that "locally unwritten" (copied or installed) files grew from a mean of 66% to 76% across 63,398 Microsoft desktop file systems between 2000 and 2004 ([Agrawal et al., FAST 2007](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)). That is where the 25% (range 10–50%) keep-fraction placeholder comes from. User-managed collections in a 348-person study had a median of about 29K files and a mean of about 193K [snippet] ([Dinneen et al., CHI 2019](http://library.usc.edu.ph/ACM/CHI2019/1proc/paper327.pdf)). Windows Search guidance, relayed by secondary sites, treats about 30K indexed items as typical and about 300K as a power user [snippet] ([itechguides](https://www.itechguides.com/windows-11-search-indexing-find-its-status-and-understand-it/)).

The two notes size the problem differently. The census treats 10K–50K, and 300K for heavy users, as the count *after* filtering. The cost model applies the 25% keep-fraction to 300K *candidates*. If the Windows Search figures already count user items, applying the filter again double-counts the saving, and the true 300K-user cost is closer to scenario D's figure with no keep-fraction, about 4× higher. `census.py` exists to settle this on volunteer machines.

### Content-defined chunking pays off on edits, not on the first index

The CDC test used 2,392 real successive versions of 60 rust-lang/book chapter files, 34.7 MB in total.

**Table 3. Chunking and dedup (measured, rust-lang/book history)**

| Metric | CDC (512/1536/4096 B) | Fixed 1,536 B | Paragraph pack |
|---|---|---|---|
| Dedup across all versions (chunks / bytes) | 71.1% / 67.7% | 37.6% / 38.8% | 70.8% / 70.6% |
| Re-embed fraction per revision (chunks / bytes) | **30.6% / 34.3%** | 66.0% / 64.8% | 31.1% / 31.4% |
| Insert one sentence: new chunks (mean, max) | **1.25, 3** | 5.99, 25 | 1.79, 12 |
| Replace one word | 1.11, 3 | 6.26, 25 | **1.06, 4** |
| Delete one paragraph | **1.23, 3** | 6.31, 26 | 2.53, 16 |
| Chunking throughput | 964 MB/s (Python/Cython); **862 MB/s** Rust with xxh3 | 2,603 MB/s | 114 MB/s |

Source: [pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md). Synthetic edits used 180 trials per cell.

The 71% cross-version dedup only applies when every historical version sits on disk. The number that matters for a live index is the per-edit re-embed fraction: CDC is about 2× better than fixed chunking on real revisions and about 5× better on small edits. A paragraph packer matched CDC except on structural edits, so the recommended cut rule is content-anchored and snapped to paragraph breaks. Software-book markdown is a favourable case, and real Word-resaved documents were not tested. The design avoids that problem by chunking extracted text, not container bytes, but that too is untested.

Initial-index dedup is weaker and poorly measured. The census found **27% redundant exact copies** among 10,358 documents on the container's root filesystem. Those were mostly vendored READMEs and licences, which are not user documents. The `~/.cargo`/`~/.rustup` subset showed 7.3% ([corpus census](../research_notes/Content%20semantic%20indexing%20benchmarks/corpus_census.md)). Microsoft lists typical dedup savings of 30–50% for user documents. That figure is in storage bytes and includes photos and media, so it does not translate to extracted text [snippet] ([Microsoft Learn](https://learn.microsoft.com/windows-server/storage/data-deduplication/overview)). Meyer and Bolosky found that whole-file dedup captures about three quarters of block-level savings on live desktops [snippet] ([USENIX FAST 2011](https://usenix.org/conference/fast11/study-practical-deduplication)). The 15% (10–25%) used in the cost model is therefore a placeholder with no direct measurement behind it. Whole-file hashing with a same-size prefilter is nearly free (44 MB read to hash 7,838 candidates), so it should ship regardless.

### Tiered static embeddings failed twice: as a gate and as a document space

The lazy-upgrade idea assumes the cheap tier finds the right candidates. It does not. Static recall@100 was only **0.836 on SciFact-sub and 0.906 on SQuAD**, which caps whatever the transformer rescores. At K=100 the result was still 0.07 below full bge on SciFact-sub. Every upgrade also moves transformer work onto the query path: 100 chunk encodings per query took about **4–7 s with bge fp32** on this CPU. Upgrading from BM25 instead works (0.788–0.792 at K=20–50) and approaches the hybrid (0.805), but it carries the same per-query encoding cost. It only fits "near instant" if the candidates are already embedded, which is what the background backlog in the recommended design provides. Dropbox Dash reportedly uses this lexical-first, rerank-later shape and acknowledges the added serving latency [snippet] ([dropbox.tech](https://dropbox.tech/machine-learning/building-dash-rag-multi-step-ai-agents-business-users)).

The asymmetric idea failed harder. Model2Vec with PCA turned off shares the teacher's axes ([distillation.py](https://raw.githubusercontent.com/MinishLab/model2vec/main/model2vec/distill/distillation.py)), but uncontextualised SIF-weighted token means sit in a skewed region of that space. Transformer queries against static documents scored 0.134–0.595, below plain static. A least-squares linear map fitted on 500 chunks helped only on the personal set (0.765 with MiniLM) and hurt elsewhere (0.273–0.488). The reverse direction scored near zero. Published prior art goes the other way: OpenSearch's inference-free sparse model puts the 67M-parameter encoder on the documents and has no query-side model at all, reaching BEIR-13 0.517 [snippet] ([HF model card](https://huggingface.co/opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill)). For a desktop, the expensive side is the documents, so that trade does not help either.

### First-chunk embedding saves most of the work and loses deep content

FirstP saved **46%** of embedding work on SciFact-sub and **93%** on the long personal documents, and it barely changed SQuAD, where paragraphs are short. On SciFact-sub, bge fell only from 0.786 to 0.776. The personal-set split shows the mechanism. Across 70 queries whose evidence was in the first chunk, FirstP matched or beat MaxP: MiniLM 0.895 vs 0.828, bge 0.873 vs 0.861. Across 22 queries whose evidence was deeper, it collapsed: bge **0.509 vs 0.920**, MiniLM 0.550 vs 0.905. This is a much larger loss than the classic result. Dai and Callan measured FirstP at about 0.44 vs MaxP 0.47 nDCG@20 on Robust04 news [snippet, flagged unverified by the aggregator] ([sotaverified](https://sotaverified.org/papers/deeper-text-understanding-for-ir-with)). Long, heterogeneous files evidently punish FirstP more than news articles do. Prepending the title did not fix it (bge 0.797). BM25 over the full text is the likely fix, because it already scored 0.852 on this set with no embeddings, but that combination is unmeasured.

Truncation also pays off superlinearly inside the transformer. On MiniLM int8 at one thread, a 128-token window cost 7.8 ms, 256 tokens 18.4 ms and 512 tokens 61 ms. That sweep ran on a contended machine, so treat it as relative ([pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md)).

### Opportunistic scheduling is plausible and entirely unmeasured

Nothing about scheduling was benchmarked. The VM had no `/sys/class/powercap`, no QoS classes and no battery. The case rests on vendor and third-party sources. Microsoft says EcoQoS cut CPU power by up to 90% and finished the same work with less than half the CPU energy, and it names indexing services as a target [vendor] ([Microsoft devblogs](https://devblogs.microsoft.com/performance-diagnostics/introducing-ecoqos/)). Spotlight indexing runs at background QoS 9 on E-cores and cannot move to idle P-cores, while Apple's own text extraction runs at Utility QoS ([Eclectic Light](https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/)). That suggests a two-level policy: recent and hot files at Utility, the backlog at Background. The "embed while the file is hot in page cache" benefit has no measurement anywhere, and extraction is CPU-bound, so the I/O saving is probably small. A cold pdfium pass did take **2.4×** the warm time on the sample corpus, so first-touch I/O is not zero.

## Cost: from about 98 CPU-hours to about 2 for a heavy user

### Extraction is not the bottleneck if the parser is native

**Table 4. Extraction, single thread, warm (measured)**

| Input | pypdfium2 | PyMuPDF | pdfminer.six | pdfium-render (Rust) | lopdf (Rust) | pdf-extract (Rust) |
|---|---|---|---|---|---|---|
| Generated PDF, 72 pages, 305K chars | 67 ms (0.93 ms/pg) | 72 ms | 1,575 ms | 96 ms | 20.7 ms (lossy) | 338 ms |
| GeoTopo real PDF, 117 pages, German + maths | 138 ms (1.18 ms/pg) | 155 ms | 5,960 ms | 138 ms | 325 ms (lossy) | 1,723 ms |

| OOXML, 1p / 10p / 100p | Object-model library (python-docx etc.) | Raw zip + regex (Python) | Raw zip + quick-xml (Rust) |
|---|---|---|---|
| docx | 7.9 / 10.7 / 32.8 ms | 0.08 / 0.24 / 1.47 ms | 0.04 / 0.16 / 1.57 ms |
| pptx | 3.6 / 11.3 / 76.3 ms | 0.20 / 1.01 / 8.6 ms | 0.09 / 0.67 / 6.1 ms |
| xlsx | 2.3 / 4.9 / 24.5 ms | 0.07 / 0.27 / 2.16 ms | 0.03 / 0.20 / 1.79 ms |

Source: [pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md).

pdfium is the measured choice for Rust. It is licence-compatible (BSD/Apache), whereas MuPDF is AGPL. lopdf garbled umlauts and maths symbols ("berdeckung" for "Überdeckung"), and pdf-extract was 5–15× slower and known to panic on some files. Across 41 real edge-case PDFs (301 pages), pdfium averaged 1.27 ms/page with 2 open failures. Raw zip+XML matched the object-model libraries' character counts within 2% at 10–100× the speed. All OOXML inputs were generated, so real Word files with heavier run markup are untested. Scanned PDFs were not timed: OCR is a Phase 3 gate item and would cost 100–1000× more per page.

### Embedding dominates, and the two agents disagree on how fast MiniLM is

**Table 5. Encoder throughput, single thread (measured)**

| Source and conditions | Chunk length | MiniLM fp32 | MiniLM int8 | 12-layer fp32 | 12-layer int8 | Static |
|---|---|---|---|---|---|---|
| Pipeline agent, quiet machine, ORT 1.32 | 400 tokens | 94 ms (10.7/s) | **36 ms (28/s)** | 164 ms (proxy) | 77 ms (proxy) | 0.030 ms CPU (Rust backend, random-table proxy) |
| Pipeline agent, sequence sweep, contended | 256 tokens | 50.5 ms | 18.4 ms | — | — | — |
| Quality agent, contended, ORT 1.29 | 256 tokens | 80 ms (12.5/s) | 44 ms (22.7/s) | 172 ms (5.8/s, real bge) | 81 ms (12.3/s, real bge) | 0.14–0.18 ms (5,700–7,300/s, Python) |

Sources: [pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md), [quality ladder](../research_notes/Content%20semantic%20indexing%20benchmarks/quality_ladder.md).

The notes conflict, and the table shows where. At the same 256-token length, the quality agent's MiniLM was about **1.6× slower in fp32 and 2.4× slower in int8** than the pipeline agent's sweep. Three causes are plausible, and the data cannot separate them. The quality agent ran under a sibling benchmark process on the same 4 vCPUs. It used onnxruntime 1.29 rather than 1.32. And it recorded only AVX2, while the pipeline agent confirmed AVX-512, VNNI and AMX on what appears to be the same VM class; whether ORT used AMX-int8 kernels was not verified. The quality agent's 4-thread scaling was poor (1.8× for MiniLM), consistent with contention.

The static numbers also differ: 5,700–7,300 chunks/s in single-threaded Python versus 27K–35K/s through model2vec's Rust backend. The two agents' tokenizer-alone rates (about 9,500 chunks/s at 256 tokens versus 2,000–2,500 at 400) differ by more than chunk length explains, and that remains unresolved. None of this changes a conclusion. Static is **at least about 1,000× cheaper** than int8 MiniLM either way, and the cost model uses the pipeline agent's quiet 400-token CPU-seconds, which agreed within about 10% between its own contended and quiet runs.

Three operational results are solid. Batch size 1 per process beat larger batches on CPU at 400 tokens, and batch 32 pushed RSS from about 275 MB to about 1.3 GB. Four independent 1-thread int8 workers reached **100.6 chunks/s**, about 90% linear scaling, and beat ORT intra-op threading (64–68 chunks/s). Query encoding costs 2.1 ms for MiniLM int8 and 5.0 ms for bge int8 (contended median), so the query side fits an interactive budget.

### The levers stack to about 54× at 300K documents

The cost model assumes 10 KB of text per document (a placeholder from the brief), or 6.76 chunks of 400 tokens. It charges 7.7 ms of non-embedding CPU per document: 5 ms extraction (assumed), 2.7 ms tokenization and 0.02 ms CDC. Wall time assumes 4 cores at 90% scaling, and energy assumes 5–10 W per busy core.

**Table 6. CPU-hours / wall-hours on 4 cores / kWh (derived from measured per-chunk costs and placeholders)**

| Scenario | 10K docs | 50K docs | 300K docs |
|---|---|---|---|
| A: 12-layer fp32, every chunk (proxy) | 3.25 / 0.90 / 0.016–0.033 | 16.3 / 4.5 / 0.08–0.16 | **97.6 / 27.1 / 0.49–0.98** |
| A2: MiniLM int8, every chunk | 0.70 / 0.19 / 0.003–0.007 | 3.49 / 0.97 / 0.017–0.035 | 20.9 / 5.8 / 0.10–0.21 |
| B: 12-layer int8, every chunk (2.2×, measured) | 1.51 / 0.42 / 0.008–0.015 | 7.53 / 2.09 / 0.04–0.08 | 45.2 / 12.5 / 0.23–0.45 |
| C: B + provenance keep 25% (placeholder) | 0.38 / 0.10 | 1.88 / 0.52 | 11.3 / 3.1 / 0.06–0.11 |
| D: C + dedup 15% (placeholder) | 0.32 / 0.09 | 1.60 / 0.45 | 9.6 / 2.7 / 0.05–0.10 |
| E: D + transformer on first chunk only | 0.06 / 0.02 | 0.30 / 0.08 | **1.81 / 0.50 / 0.009–0.018** |
| F: static only on the D set | 0.01 / <0.01 | 0.03 / 0.01 | 0.16 / 0.05 / ~0.001 |

Source: [pipeline cost](../research_notes/Content%20semantic%20indexing%20benchmarks/pipeline_cost.md). Blank kWh cells were not computed in the notes.

Read Table 6 with the quality results beside it. Scenario E embeds the non-first chunks with a static model. The quality ladder shows those static vectors add little over BM25, so the recommended design replaces them with BM25, whose indexing cost was not measured. Scenario F is cheap and too weak to ship on its own (0.50–0.63 nDCG@10). The 12-layer rows use a proxy graph with real bge-small's FLOPs. Real bge-small measured 172 ms fp32 per 256-token chunk under contention, which is in the same range. Provenance is linear: at 300K in scenario D, a keep-fraction of 10% gives 3.9 CPU-hours and 50% gives 19.2.

Two caveats push the real numbers up. No consumer laptop was measured, and this server's AVX-512/VNNI/AMX flatters int8. The notes estimate 1.5–2.5× from int8 on recent laptops and less on Apple through the ORT CPU provider, an inference. Background QoS on E-cores will also stretch wall time several-fold. Incremental cost is small: an edited 10 KB document re-embeds 1.1–1.25 chunks under CDC, about 0.1 s of 12-layer int8 CPU, against about 0.5 s with fixed chunking.

## Open questions and the experiments that settle them

The biggest unknowns are inputs that only real machines can supply. Five experiments would turn the placeholders into measurements, ordered so that the cheapest can change the design first.

**Table 7. Next experiments**

| Open question | Experiment | What it changes |
|---|---|---|
| Does BM25 over all text plus FirstP embeddings recover deep-content queries? | Run the untried rung on the personal set and the built-but-unencoded SQuAD article set (490 articles, 12.7K chunks); add a "first 2 chunks" and a 128-token variant | Whether the backlog of non-first chunks is needed at all |
| What are the real keep-fraction, duplicate rate and text per document? | Volunteers run `census.py --json` on Windows, macOS and Linux homes; exercise the OneDrive/iCloud placeholder skip | Replaces the 25%, 15% and 10 KB placeholders, and resolves whether 300K is pre- or post-filter |
| Does quality hold on a second standard set and on real user queries? | NFCorpus/FiQA/ArguAna via an unblocked mirror; a labelled set of vague-recall queries over opt-in real folders | Rung ordering and fusion α; the personal set is 95 docs labelled by one author |
| Is a retrieval-tuned static or static-sparse model a usable cheap tier? | Benchmark potion-retrieval, blink-8M and shimmer once Hugging Face is reachable; test static at K=200–1000 | Revives or buries a static first stage |
| What do laptops actually cost in time and energy? | Rerun the encoder and extraction benches on Apple M-series (`powermetrics`), an AVX2-only x86 laptop under EcoQoS, and Linux with RAPL; include E-core-only and battery-saver runs | Replaces assumed energy, sets the first-run UX and validates scheduling |

Smaller items also remain open. BM25 index build cost and size were not measured. CDC behaviour on Word-resaved DOCX extracted text is untested. Recency features need user-folder mtimes, because package trees restore epoch dates (5,704 container docs looked ≥5 years old). Legacy `.doc`, iWork, `.epub` and mail stores are not extracted. Whether ORT used AMX kernels here is unknown. Significance testing should accompany the next quality run, since differences under about 0.015 nDCG are within noise at these query counts.

## Conclusion

The cost problem turned out to be about choosing which text gets a transformer, not about finding a cheaper vector. Every attempt to substitute a cheap vector space (static tiers, asymmetric encoders, static fusion) lost to plain BM25 or barely matched it. Every attempt to embed less of the right text (provenance, first chunk, CDC on edits) cut work by multiples. Lexical retrieval is the part that makes cheap dense indexing safe: it covers the deep-content queries that FirstP drops, it absorbs most of the int8 quality loss, and it is already the first-stage shape that production systems such as Dropbox Dash use.

The remaining risk sits in inputs, not algorithms. The headline 54× saving at 300K documents depends on a 4× provenance factor that has never been measured on a real home directory, and on server cores that laptops do not have. One `census.py` round across volunteer machines and one laptop benchmark pass would convert most of this report's placeholders into measurements before any Phase 3 code is written.

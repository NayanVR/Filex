# Literature: making local content-semantic indexing cheap enough for a desktop file explorer

Collected 2026-12-16. Network note: from this session, these hosts would not resolve: huggingface.co, arxiv.org, usenix.org, opensearch.org, sbert.net, dropbox.tech, cs.uwaterloo.ca, research.cs.wisc.edu. Primary sources on raw.githubusercontent.com could be fetched. Anything that came only from search-engine summaries is marked [snippet]. Numbers marked [snippet] still need checking against the primary PDF.

## Q1. Static embeddings (model2vec/potion, static-retrieval-mrl, WordLlama) vs MiniLM/bge: quality and speed (supports ideas 3 and 4)

### Takeaway
Static embedding models are about 100x to 400x faster than small transformers on a CPU. On retrieval they lose roughly 4 to 11 nDCG/MTEB-retrieval points against all-MiniLM-L6-v2, and about 13 points against bge-base on NanoBEIR. The best current static models, such as Minish Lab's blink-8M, close part of that gap, but they still trail BM25 on BEIR. A static model alone is therefore a weak first tier. The tiered design (idea 3) only makes sense if it is paired with lexical/BM25 or with a transformer upgrade.

### Cited Findings
- **MTEB(eng, v2), 41 tasks; static models at 256 dims (Minish Lab results page, current main branch):**

  | Model | Mean (task) | Retrieval |
  |---|---|---|
  | all-MiniLM-L6-v2 | 59.03 | 42.92 |
  | blink-8M | 55.35 | 38.86 |
  | potion-base-32M | 54.02 | 31.94 |
  | potion-retrieval-32M | 53.70 | 34.64 |
  | potion-base-8M | 53.30 | 31.22 |
  | static-retrieval-mrl-en-v1 | 52.00 | 33.87 |
  | GloVe 300d | 46.13 | 21.80 |

  Source: [model2vec results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)
- **BEIR-15 nDCG@10 on the same page:** blink-8M (dense static) 37.7, BM25 41.3, shimmer (Minish's sparse static model, 76k params, under 1 MB) 43.0. On RTEB(eng, beta): blink-8M 30.8, BM25 32.2, shimmer 39.6. The dense static model loses to BM25 on BEIR. — [model2vec results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md); sizes from the [model2vec README](https://raw.githubusercontent.com/MinishLab/model2vec/main/README.md)
- **Model sizes:** blink-8M has 7.7M params and takes about 30 MB on disk. Minish's README claims "up to 30,000 times faster than transformer-based embeddings on a CPU", with no hardware or baseline stated, so treat it as marketing. — [model2vec README](https://raw.githubusercontent.com/MinishLab/model2vec/main/README.md)
- **Classification throughput, same page, hardware not stated:** model2vec finetuned 81,018 samples/s and MiniLM finetuned 274 samples/s, about 300x. — [results README](https://raw.githubusercontent.com/MinishLab/model2vec/main/results/README.md)
- **static-retrieval-mrl-en-v1, NanoBEIR nDCG@10 (Hugging Face blog by Tom Aarsen, Jan 2025; the source file has no date):**

  | Model | NanoBEIR nDCG@10 |
  |---|---|
  | static-retrieval-mrl-en-v1 | 0.5032 |
  | all-MiniLM-L6-v2 | 0.5623 |
  | all-mpnet-base-v2 | 0.5757 |
  | bge-base-en-v1.5 | 0.6376 |
  | BM25 | 0.4518 |

  The post describes the static model as 87.4% of mpnet's score. — [HF blog source](https://raw.githubusercontent.com/huggingface/blog/main/static-embeddings.md)
- **Speed, i7-13700K CPU and RTX 3090 GPU, GooAQ queries, sentences/s:**

  | Model | CPU | GPU |
  |---|---|---|
  | static-retrieval-mrl | 107,420 | 97,171 |
  | all-MiniLM-L6-v2 | 1,739 | 16,942 |
  | bge-base-en-v1.5 | 265 | 4,363 |
  | mpnet | 270 | 4,043 |

  On CPU the static model is about 62x faster than MiniLM and about 400x faster than bge-base and mpnet. These inputs are short queries; long document chunks shrink the transformer numbers much more than the static ones. — [HF blog source](https://raw.githubusercontent.com/huggingface/blog/main/static-embeddings.md)
- **static-retrieval-mrl Matryoshka:** native 1024 dims, trained at [32…1024]. At 512 dims the score is 0.4957 vs 0.5031, a 1.47% loss for half the size. The model is English-only and was deliberately not trained on BEIR training splits; the authors say many transformer baselines were trained on them. The post leaves chunking and max length to the user and warns that embeddings of very long docs may degrade. Training took 17.8 h and about 2.6 kWh. — [HF blog source](https://raw.githubusercontent.com/huggingface/blog/main/static-embeddings.md)
- **WordLlama, MTEB by category; WL256 is the 16 MB default:**

  | Category | WL256 | all-MiniLM-L6-v2 | GloVe 300d |
  |---|---|---|---|
  | Reranking | 52.03 | 58.04 | 43.29 |
  | STS | 67.91 | 78.90 | 61.85 |
  | CQADupStack | 24.12 | 41.32 | 15.47 |

  No MTEB retrieval average is reported, and the speed benchmark (i9 12th gen, single core) appears only as a chart. — [WordLlama README](https://raw.githubusercontent.com/dleemiller/WordLlama/main/README.md)

### Inferences
- The retrieval gap between static and MiniLM is about 4 points for blink-8M and about 9 to 11 points for potion/static-retrieval-mrl (MTEB retrieval, 256-d). Against bge-base it is about 13 NanoBEIR points.
- BM25 is roughly as good as the static dense models on BEIR, and a static sparse model (shimmer) beats both. A cheap first tier should probably be hybrid (BM25 or static-sparse plus static-dense), not static-dense alone.
- WordLlama is weakest on retrieval-like tasks (CQADupStack 24 vs 41), so it is a poor candidate for the content tier.

### Gaps
- Published per-token or per-chunk throughput for static models on long (256 to 512 token) chunks. The published numbers are for short queries. In principle static encoding is tokenization plus a table lookup and mean, so it is linear in tokens, but I found no figure for it.
- No BEIR full-set numbers for static-retrieval-mrl, only NanoBEIR.
- I could not fetch the potion launch blog; it is on huggingface.co, which is blocked.

## Q2. Asymmetric encoders: cheap doc side and expensive query side, plus Model2Vec distillation and teacher space (idea 4)

### Takeaway
Learned sparse retrieval that needs no inference at query time already exists and is shipped by OpenSearch. The doc-v3-distill model reaches BEIR-13 nDCG@10 0.517 with 0M query-side parameters, because the query side is just tokenization plus IDF. That is the reverse of what idea 4 proposes: the documents carry the expensive 67M-param encoder and the query side is cheap. I found no published system with a cheap static document encoder and an expensive transformer query encoder in a shared space, so the direction proposed here looks novel and unvalidated. Model2Vec's output can stay in teacher dimensionality if PCA is turned off, but it is SIF-reweighted and uncontextualized, so it only approximates the teacher's space.

### Cited Findings
- **opensearch-neural-sparse-encoding-doc-v3-distill:** BEIR-13 average nDCG@10 0.517, 67M doc-side params, 0M query-side params (the query is only tokenized), avg FLOPS 1.8. The OpenSearch blog lists v3-gte at 0.546. — [snippet: HF model card](https://huggingface.co/opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill), [snippet: sbert.net pretrained sparse models](https://sbert.net/docs/sparse_encoder/pretrained_models.html), [snippet: OpenSearch blog](https://opensearch.org/?p=7159)
- **Geng et al., "Towards Competitive Search Relevance For Inference-Free Learned Sparse Retrievers" (arXiv 2411.04403, Nov 2024):** the paper reports +3.3 nDCG@10 on BEIR-13 over the prior inference-free state of the art. Follow-up work includes "Exploring ℓ0 Sparsification for Inference-free Sparse Retrievers" (arXiv 2504.14839) and "Effective Inference-Free Retrieval for Learned Sparse Representations" (arXiv 2505.01452). — [snippet: arXiv 2411.04403](https://arxiv.org/html/2411.04403v2)
- **Model2Vec distillation code, current main branch:**
  - It runs a forward pass of the teacher over every vocabulary token, then pools (mean by default; first, last and pooler are also offered), then applies PCA, then SIF weighting, then quantization.
  - `pca_dims` defaults to 256, and the docstring says "If this is None, we don't apply PCA".
  - `sif_coefficient` defaults to 1e-4.
  - With PCA off, the hidden dimension equals the teacher's. — [distillation.py](https://raw.githubusercontent.com/MinishLab/model2vec/main/model2vec/distill/distillation.py)
- **The SIF formula is documented inconsistently.** Older PyPI READMEs give w = 1e-3/(1e-3+p); the current code default is 1e-4. — [snippet: PyPI model2vec](https://pypi.org/project/model2vec/)
- **The original Model2Vec blog describes the result as "completely uncontextualized":** token vectors are averaged at inference. — [snippet: HF blog Pringled/model2vec](https://huggingface.co/blog/Pringled/model2vec)

### Inferences
- With `pca_dims=None`, a model2vec student lives in the teacher's coordinates up to per-token SIF scaling. Cosine similarity of a mean is not invariant to per-token weights, but the axes are shared. So it is plausible, but unmeasured, that teacher-encoded queries can be scored against student-encoded docs.
- Retrieval-tuned static models (potion-retrieval, static-retrieval-mrl) are trained further after distillation, and that training moves them out of the teacher's space. Only the raw distilled output is a candidate for cross-space scoring.
- The OpenSearch evidence points the other way for a desktop. It shows that one side can be made inference-free while keeping about 0.52 BEIR, but the expensive side is the documents. For a desktop with thousands of docs, an inference-free query side matters less than a cheap doc side.
- An asymmetric variant that is already proven and cheap at query time is static sparse (shimmer, 43.0 BEIR-15) plus a transformer rerank of the top-K.

### Gaps
- No published BEIR number for "teacher query encoder × distilled static doc encoder", whether with or without PCA. This needs a benchmark.
- I could not fetch the full BEIR table for doc-v2-distill or doc-v1 (arxiv.org, opensearch.org and sbert.net are blocked).

## Q3. Embedding less text per document: FirstP vs MaxP, truncation, Dropbox (idea 5)

### Takeaway
The classic result is from Dai & Callan (SIGIR 2019), which used BERT rerankers with passage aggregation. On Robust04, taking the best passage (MaxP) or summing passage scores (SumP) beat using only the first passage (FirstP) by about 3 nDCG@20 points (0.47 vs 0.44). This number comes from an aggregator marked unverified. A later reproduction confirms that MaxP is generally best and that MaxP and SumP differ only slightly. Embedding only the beginning of a doc therefore costs a modest but real amount of quality. I found no published "first 512 tokens" rule for Dropbox.

### Cited Findings
- **Dai & Callan, SIGIR 2019 (arXiv 1905.09217), Robust04 nDCG@20:** BERT-MaxP 0.47, BERT-SumP 0.47, BERT-FirstP 0.44. These are rounded and flagged "Unverified" by the aggregator. — [snippet: sotaverified](https://sotaverified.org/papers/deeper-text-understanding-for-ir-with)
- **ECIR 2021 reproducibility paper from Jimmy Lin's group:** MaxP was most effective except for description queries on ClueWeb09, and MaxP and SumP differed only slightly everywhere. — [snippet: cs.uwaterloo.ca PDF](https://cs.uwaterloo.ca/~jimmylin/publications/978-3-030-72240-1_11.pdf)
- **Long-document ranking leaderboard study (Boytsov et al., arXiv 2207.01262):** this is the follow-on evaluation of long-document models versus FirstP. I could only see it in search results, not its numbers. — [snippet](https://ar5iv.labs.arxiv.org/html/2207.01262)
- **Dropbox semantic search (dropbox.tech, Dec 2024):** Dropbox chose a modified multilingual-e5-large. It describes "various nuanced strategies for chunking" and an overlap parameter because documents range from very small to very large. — [snippet: dropbox.tech](https://dropbox.tech/machine-learning/selecting-model-semantic-search-dropbox-ai), [snippet: The Stack summary](https://thestack.technology/dropboxs-vector-search-challenges-and-model-choices-2)
- **Dropbox Dash, later posts:** third-party summaries say Dash does lexical retrieval first and then semantic reranking, with chunking at query time, and acknowledge the added serving latency. — [snippet: dropbox.tech Dash RAG post](https://dropbox.tech/machine-learning/building-dash-rag-multi-step-ai-agents-business-users), [snippet: ZenML summary](https://www.zenml.io/llmops-database/building-a-universal-search-product-with-rag-and-ai-agents.md)

### Inferences
- FirstP is about 6% relative worse than MaxP on Robust04 news (0.44 vs 0.47). The gap is likely larger for long, heterogeneous desktop files such as reports and logs, and smaller for short notes. This is inference, not measured.
- Dash's pipeline (lexical candidates, then semantic rerank with chunking deferred to query time) is real-world prior art for lazy, query-driven embedding. It is close to idea 3's "lazy query-time upgrade of top candidates".

### Gaps
- I could not confirm the "Dropbox Dash 512 tokens" claim. It was not found in any reachable source and should not be stated without the original post.
- Exact Dai & Callan tables (title vs description, ClueWeb09) were not retrieved.
- I found no study that compares a doc-summary embedding against full chunking for retrieval quality.

## Q4. Dedup rates, user-document share, and CDC (ideas 1 and 2)

### Takeaway
Desktop studies from Microsoft show heavy redundancy. Most of it comes from system and application files, not user documents. Microsoft lists typical dedup savings for user documents as only 30 to 50%, compared with 50 to 60% for general file shares and 95% for VHD libraries. Whole-file dedup captures about 75% of block-level dedup savings on live file systems. For a provenance-filtered user-document corpus, this suggests that content hashing (whole-file plus CDC) helps, but much less than the disk-wide numbers imply. Most of the savings comes from not indexing system and app content at all, which is idea 1.

### Cited Findings
- **Meyer & Bolosky, "A Study of Practical Deduplication" (FAST 2011, Best Paper; FAST '23 Test of Time):** 857 Microsoft desktops over 4 weeks. Whole-file dedup gets about three quarters of the savings of the most aggressive block-level dedup on live file systems, and 87% for backup images. — [snippet: usenix.org](https://usenix.org/conference/fast11/study-practical-deduplication), [snippet: highscalability summary](https://highscalability.com/paper-a-study-of-practical-deduplication/)
- **Agrawal, Bolosky, Douceur & Lorch, "A Five-Year Study of File-System Metadata" (FAST 2007):** 63,398 file systems from Windows desktops at Microsoft, 2000 to 2004. Mean file size grew from 108 KB to 189 KB, and files per file system grew from 30K to 90K (unclear whether mean or median). — [snippet: usenix FAST07](https://www.usenix.org/conference/fast-07/five-year-study-file-system-metadata)
- **El-Shimi et al., "Primary Data Deduplication – Large Scale Study and System Design" (USENIX ATC 2012, pp. 285–296):** this paper is the basis of Windows Server 2012 dedup. Microsoft's current documentation gives typical savings of 30 to 50% for user documents (Office, photos, music, video), 50 to 60% for general file shares, and up to 95% for virtualization libraries. — [snippet: MSR page](https://microsoft.com/en-us/research/?p=346382), [snippet: Microsoft Learn dedup overview](https://learn.microsoft.com/windows-server/storage/data-deduplication/overview)
- **FastCDC (Xia et al., USENIX ATC 2016):** about 10x faster than Rabin-based CDC and about 3x faster than Gear/AE-based CDC, with nearly the same dedup ratio as Rabin. — [snippet: USENIX ATC16](https://www.usenix.org/conference/atc16/technical-sessions/presentation/xia), [snippet: PDF mirror](https://ranger.uta.edu/~jiang/publication/Conferences/2016/2016-USENIX-ATC-FastCDC-%20Design%20of%20a%20Fast%20and%20Efficient%20Content-Defined%20Chunking%20Approach%20for%20Data%20Deduplication.pdf)
- **Independent CDC benchmark (arXiv 2610.13704, 2026):** Gear runs at about 13 instructions/byte, giving 652 MiB/s on random data with a 2 KiB target chunk. A Rust implementation exists (the `fastcdc` crate). — [snippet: arXiv 2610.13704](https://arxiv.org/pdf/2610.13704), [docs.rs fastcdc](https://docs.rs/crate/fastcdc/4.0.0/source/src/v2016/mod.rs)

### Inferences
- CDC throughput of hundreds of MiB/s to GB/s is negligible next to embedding throughput (tens of KB/s to MB/s of text). Chunking cost is therefore not a concern; the question is only whether dedup hit rates on user text justify the bookkeeping.
- **A mismatch to flag:** byte-level CDC chunk boundaries do not line up with semantic or token boundaries. CDC on extracted text, not raw bytes, is needed for formats like DOCX and PDF, where a small edit changes the compressed container bytes everywhere. This is inference and needs benchmarking.
- In user documents the dominant redundancy is likely whole-file copies ("report (1).docx", downloads, synced duplicates) and shared boilerplate. Whole-file hash dedup should capture most of it, consistent with the 75% figure.

### Gaps
- I found no study of the fraction of disk bytes or files that are user-authored documents versus system and application content on modern desktops. The Microsoft studies are from 2000 to 2009 and enterprise-only, and their exact type breakdowns could not be fetched because usenix.org and wisc.edu are blocked.
- I found no dedup rates measured on extracted text, which is what an embedding index would actually dedup.
- No Dropbox, Backblaze, restic or borg dedup reports were retrieved within the call budget.
- Exact block-level vs whole-file percentages from Meyer & Bolosky (my recollection: about 68% vs about 50% across a 1,000-machine set) are unverified, so I am not stating them as fact.

## Q5. Prior art for lazy, progressive or priority embedding and query-driven refinement (idea 3)

### Takeaway
Query-driven adaptive indexing for vector search is published: CrackIVF (PVLDB 2025) builds and refines an ANN index along the query distribution. Lazy, query-driven embedding of content, where vectors themselves are upgraded on demand, appears mainly in industry practice, such as Dropbox Dash's query-time chunking and rerank. I found no academic paper on tiered static-to-transformer embedding upgrades.

### Cited Findings
- **CrackIVF (Mageirakos, Wu, Alonso, ETH Zurich, PVLDB vol. 18, 2025):** an adaptive IVF index built by "cracking" around incoming queries. It can answer more than 1M queries before other approaches finish building, with 10 to 1000x faster initialization, and converges to near-optimal query time. It is evaluated only on static data and query distributions. — [snippet: VLDB PDF](https://www.vldb.org/pvldb/vol18/p3951-mageirakos.pdf), [snippet: arXiv 2503.01823](https://arxiv.org/html/2503.01823v2)
- **RECAST (arXiv 2608.06962, 2026):** a region-scoped adaptive index for exact similarity search. Only the title and abstract were seen. — [snippet](https://arxiv.org/pdf/2608.06962)
- **Dropbox Dash:** lexical first, then embedding rerank, with chunking at query time. — [snippet: ZenML summary](https://www.zenml.io/llmops-database/building-a-universal-search-product-with-rag-and-ai-agents.md)

### Inferences
- Idea 3's "index improves along the query distribution" is analogous to CrackIVF, applied to embedding quality rather than partitioning. The combination of tiered encoders with query-driven upgrade appears novel. The risk is that documents never surfaced by the cheap tier are never upgraded, which is a recall blind spot. An unconditional background upgrade pass must still exist.

### Gaps
- I found no published evidence on whether Apple Spotlight prioritizes recently used files when indexing.
- I found no paper measuring recall when a cheap first-stage embedding gates which documents receive expensive embeddings.

## Q6. Opportunistic scheduling: EcoQoS, macOS QoS, idle and AC-only (idea 6)

### Takeaway
OS facilities for low-energy background indexing exist on every platform. Windows EcoQoS is aimed explicitly at "indexing services", and Microsoft reports up to 90% lower CPU power from its own initial assessment. macOS runs Spotlight indexing at background QoS (9) on E-cores, where it cannot be promoted to P-cores. No independent whole-system energy measurement was found, and I found no measurement of the page-cache "embed while hot" benefit.

### Cited Findings
- **Microsoft "Introducing EcoQoS" (Apr 2021):** an initial assessment showed up to a 90% reduction in CPU power, and the same work completed with less than half the CPU energy. The listed targets include background services, updaters, sync engines and indexing services. — [snippet: Microsoft devblogs](https://devblogs.microsoft.com/performance-diagnostics/introducing-ecoqos/)
- **Task Manager Efficiency Mode (Feb 2022):** lowers priority, then applies EcoQoS. Microsoft reports a 14 to 76% foreground responsiveness gain under CPU contention. — [snippet: Microsoft devblogs](https://devblogs.microsoft.com/performance-diagnostics/reduce-process-interference-with-task-manager-efficiency-mode/)
- **Eclectic Light:** almost all Spotlight indexing runs at background QoS 9 on E-cores and cannot be promoted to P-cores even when they are idle. Text extraction by mediaanalysisd runs at Utility QoS instead. — [snippet: Eclectic Light QoS](https://eclecticlight.co/2025/05/09/what-is-quality-of-service-and-how-does-it-matter/), [snippet: Eclectic Light Spotlight indexing 2026-02-10](https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/)
- **A user report** says full Spotlight rebuilds on an M4 Max are slow because mds_stores is restricted to E-cores at QoS 9. This is anecdotal. — [snippet: MacRumors forum](https://forums.macrumors.com/threads/severe-spotlight-reindexing-problems-root-cause.2480836/)

### Inferences
- **The trade-off:** a background-QoS backlog is energy-efficient but slow. A first full embed of a large corpus at QoS 9 could take many times longer than at Utility QoS. Apple's own text extraction uses Utility, which suggests a two-level policy: recent and hot files at Utility, the bulk backlog at Background.
- The 90% EcoQoS number is a CPU-power best case. The energy-per-work figure ("less than half") is the more relevant one for a batch embed backlog.

### Gaps
- I found no independent measurement of whole-system energy for EcoQoS or E-core-only embedding inference.
- I found no measurement of the page-cache "embed on write while hot" savings. Document text extraction is CPU-bound for PDF and DOCX, so the I/O saving is likely small, but this is unmeasured.
- I found no Linux equivalent measurements (SCHED_IDLE, cgroup cpu.weight, power-profiles-daemon).

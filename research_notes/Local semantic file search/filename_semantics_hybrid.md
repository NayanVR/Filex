# Semantic search over filenames/paths, dense failure modes, and hybrid lexical + dense fusion

Research date: 2026-12-16. Method: web search plus fetch. **Limit:** fetching arxiv.org, dropbox.tech and techcommunity.microsoft.com failed because those hosts are outside this session's network allowlist. Figures from those sources come from search-result extracts of the primary pages, not from full-text reads. Spot-check the flagged items before quoting them in anything public.

## Q1. Does dense or semantic search work on filenames, titles or paths alone (no content)?

### Takeaway
I found no peer-reviewed benchmark of dense retrieval over filenames or paths alone. The strongest practitioner signal is Dropbox: it found filenames and paths carry real retrieval signal and gave them their **own embedding**, separate from content. A small open experiment found RRF hybrid *underperforming* dense-only on a filename+content benchmark. That suggests the benefit depends heavily on the data. The evidence here is mostly indirect: product titles, entity names, and identifiers serve as proxies.

### Cited Findings
- Dropbox (Dash semantic search model-selection write-up) reports the best results from storing **separate embeddings for the file path (path + filename) and for document content**. Content was truncated to **512 tokens** to control cost. Its reasoning is that users name their own documents, so names are a strong signal. — [Dropbox tech blog](https://dropbox.tech/machine-learning/selecting-model-semantic-search-dropbox-ai) (seen through a search extract; fetch was blocked, so I could not pull model and metric numbers)
- Lexmoryn, an open experiment on "workspace-aware semantic retrieval (filenames + content + links)", reports that **Hybrid RRF currently underperforms dense-only** on its benchmark. The authors say it still needs real workspaces and larger-scale tests. This is weak, small-N evidence. — [GitHub issue](https://github.com/hmetgundogdu/Lexmoryn/issues/1)
- A small help-centre semantic-search eval with **22 labelled queries** argues that dense vectors blur exact identifiers such as file names, and that hybrid search helps when exact tokens matter. — [alrezesi/SemanticSearch](https://github.com/alrezesi/SemanticSearch)
- Proxy: product-title search (Amazon Shopping Queries / ESCI) has about **130K unique queries and 2.6M human query-product judgments** in EN/JA/ES. — [ESCI paper (ar5iv)](https://ar5iv.arxiv.org/html/2206.06588)
- Proxy, same dataset: SQID reports NDCG of **0.8562 for a fine-tuned BERT cross-encoder baseline**, versus **0.8292 for off-the-shelf SBERT text embeddings**, 0.8107 for CLIP text, and 0.7483 for random ranking. The gap between random and the best is narrow because this is a rerank of candidate lists. The authors also warn that a different label-to-score mapping changes the baseline, so these numbers are not comparable to the original ESCI paper. — [SQID, arXiv 2405.15190](https://arxiv.org/pdf/2405.15190)
- I found no clean BM25-vs-dense nDCG number on ESCI in the search snippets. A later paper says BM25 "remains effective when exact product attributes matter". — [arXiv 2606.07075](https://arxiv.org/pdf/2606.07075) (snippet only)

### Inferences
- Filenames behave like product titles, in that they are short and full of attributes, IDs, dates and versions. On such strings, off-the-shelf bi-encoders trail fine-tuned cross-encoders by a few nDCG points. ESCI's own baselines suggest lexical matching remains competitive, but I could not verify the exact numbers.
- Filenames such as `IMG_2041.jpg` carry essentially no semantic content, so an embedding cannot recover meaning that is not in the string. Semantic gains can only come from descriptive names (`q3_budget_final_v2.xlsx` → "budget spreadsheet") or from path context (folder names). The Dropbox choice to embed the *full path* fits this. (Inference; not measured.)

### Gaps
- I found no published nDCG or recall numbers for dense retrieval over filenames or paths only, and no study of how tokenizers split `snake_case`, `camelCase`, dates or `v2` inside filenames and what that does to retrieval quality.
- Dropbox's model list, metrics and latency were not retrievable (blocked host).
- I found no CodeSearchNet-style identifier-only (function-name) retrieval numbers in this pass.

## Q2. How do dense embeddings fail on short queries or strings (exact terms, numbers, rare tokens, entities)?

### Takeaway
There is a robust published finding that dense retrievers generalize poorly to rare entities and exact surface forms. On EntityQuestions, BM25 beats DPR by about 22 points of top-20 accuracy on average, and by about 50 points on some relation types. Practitioner demos show near-identical vectors for strings that differ in one digit. This is exactly the failure profile of filenames: version numbers, dates, IDs, invoice numbers.

### Cited Findings
- EntityQuestions (Sciavolino et al., EMNLP 2021): DPR trained on NQ averages **49.7% top-20 accuracy versus 72.0% for BM25**. On "Where was [E] born?", BM25 beats DPR by **49.9 points absolute**. Gaps are largest for person entities. Multi-dataset DPR training only reaches **56.7%**. REALM averages **19.6%**. Dense retrievers "can only generalize to common entities unless the question pattern is explicitly observed during training", and data augmentation does not fix this. — [ACL Anthology](https://aclanthology.org/2021.emnlp-main.496); [arXiv 2109.08535](https://arxiv.org/abs/2109.08535v3)
- BEIR (Thakur et al. 2021): BM25 is a "robust baseline". Dense and sparse learned embeddings "can substantially underperform" BM25 zero-shot. Reranking and late-interaction models are best on average but at "high computational costs". — [BEIR arXiv 2104.08663](https://arxiv.org/pdf/2104.08663)
- "Resources for Brewing BEIR" (Kamalloo et al. 2023) states that the first dense models evaluated on BEIR were **worse overall than BM25 zero-shot**. — [arXiv 2306.07471](https://arxiv.org/pdf/2306.07471)
- Elastic finds dense models beat BM25 on MS MARCO, where they were trained, but are "usually worse out-of-domain". BM25 "performs well in a zero-shot setting and even the most advanced dense models struggle to compete on every data set". — [Elastic Search Labs](https://www.elastic.co/search-labs/blog/improving-information-retrieval-elastic-stack-benchmarking-passage-retrieval)
- Qdrant course demo: dense-only search scores the wrong product **"Nike Pegasus 41" at 0.8626 against 0.8713 for the correct "Pegasus 40"**, so the two differ by 0.009 cosine on a one-digit difference. — [Qdrant course](https://qdrant.tech/course/beginners/module-3/where-we-left-off/)
- Tutorial: the embeddings of "Order #1766" and "#1767" come out nearly identical, because embeddings capture semantic context rather than exact tokens. The recommendation is to route ID- or code-shaped queries to exact or keyword match. — [RAG tutorial](https://nitinkc.github.io/RAG-LearningTutorial/04-exact-match/why-semantic-fails/) (practitioner, not peer-reviewed)
- Cosine scores are not calibrated across models: in some models 0.85 can mean "completely unrelated". — [levelup article](https://levelup.gitconnected.com/the-limits-of-vector-search-in-rag-cosine-similarity-and-the-lexical-gap-299fa2268d54) (practitioner)
- Asymmetric prefixes (E5): the model card says inputs must start with `query: ` or `passage: `, and to use `query: ` for symmetric tasks. — [intfloat/e5-large-v2](https://huggingface.co/intfloat/e5-large-v2)
- The measured cost of getting prefixes wrong is small but real. One multilingual-e5-large table averages **81.55 vs 81.29** between prefix variants. — [HF discussion](https://huggingface.co/intfloat/multilingual-e5-large/discussions/34)
- On e5-small-v2, dropping prefixes cost **about 1.6 nDCG points on FiQA**. Putting `passage:` on queries hurts more than no prefix. — [Mixpeek guide](https://mixpeek.com/guides/do-e5-and-bge-embeddings-need-query-and-passage-prefixes.md) (vendor; 3 small models)

### Inferences
- File-explorer queries are short (see Q4: 1.6 words on average in SIS) and are often fragments of the name the user remembers. That is the "exact surface form / rare entity" regime where EntityQuestions and BEIR show BM25 or substring matching winning by large margins.
- A dense-only filename search would likely rank `report_v3` close to `report_v4`, and `invoice-2024-03` close to `invoice-2024-04`. That is useless for known-item search unless a lexical signal dominates. (Inference from the Qdrant and tutorial demos.)

### Gaps
- I found no study isolating 1–3-word query performance of dense versus BM25 on short documents. I could not retrieve the per-dataset BEIR nDCG@10 table (arxiv fetch blocked), so I give no BM25 or dense averages here.

## Q3. How much do hybrid BM25 + dense fusion (RRF, convex combination) and rerankers help?

### Takeaway
Fusion reliably lifts average quality over BM25 alone: +18% NDCG@10 (Elastic), more than 6 points (BEIR reproductions), and a 49% drop in retrieval failures (Anthropic). Over the best single neural retriever, the gain is small: +1.4% for Elastic RRF over ELSER. Tuned convex combination tends to beat RRF, but its weight is dataset-specific. Cross-encoder reranking adds the largest further jump (Azure: +11.7 NDCG@3 on customer data) and costs roughly 1–7 ms per candidate on CPU.

### Cited Findings
- **Elastic:** RRF of BM25 + ELSER (k=20, N=1000) raised average BEIR NDCG@10 by **1.4% over ELSER alone and 18% over BM25 alone**, and was "better or similar to BM25 alone for all test data sets". An oracle that picks the best method per dataset would give +3% and +20%. Weighted linear combination beat RRF on average, but "the optimal weight varies significantly" across datasets and models. It is unclear from the extract whether these figures are relative or absolute. — [Elastic Search Labs](https://www.elastic.co/search-labs/blog/improving-information-retrieval-elastic-stack-hybrid)
- **BEIR reproductions:** Contriever + SPLADE fused by score averaging gains **more than 6 points on average** and beats BM25 on all datasets **except Signal-1M and Touche-2020**. — [arXiv 2306.07471](https://arxiv.org/pdf/2306.07471)
- **Bruch, Gai, Ingber (ACM TOIS 2023):** convex combination of normalized scores **outperforms RRF** both in-domain and out-of-domain. RRF is **sensitive to its parameters**, and a tuned RRF generalizes poorly out of domain. The choice of normalization matters little. CC needs only a small set of examples to tune its single weight. — [arXiv 2210.11934](https://arxiv.org/abs/2210.11934); [Pinecone summary](https://www.pinecone.io/research/an-analysis-of-fusion-functions-for-hybrid-retrieval/)
- **Azure AI Search (2023, Ada-002):** on a customer dataset, NDCG@3 was **40.6 keyword, 48.4 hybrid (RRF), 60.1 hybrid + semantic reranker**. On MIRACL, NDCG@10 was **58.8 hybrid versus 72.0 with the reranker**. The BEIR column showed a smaller gain (about 48.4 to 50.0; the column assignment is uncertain in the extract). — [Microsoft Tech Community](https://techcommunity.microsoft.com/t5/azure-ai-foundry-blog/azure-ai-search-outperforming-vector-search-with-hybrid/ba-p/3929167) (vendor; full page fetch blocked)
- **Azure newer whitepaper:** with text-embedding-3-large, the reranker gives **up to +22 NDCG@3 over hybrid**, tested on 90+ datasets in 19 languages, about 2x the previous ranker's +13. Query rewriting adds **+4 NDCG@3**. Microsoft recommends k=50 as the reranker's input. — [Azure whitepaper PDF](https://cdn-dynmedia-1.microsoft.com/is/content/microsoftcorp/microsoft/final/en-us/microsoft-brand/documents/ai-search-query-engine-performance-whitepaper.pdf); [Learn: hybrid search](https://learn.microsoft.com/azure/search/hybrid-search-overview)
- **Anthropic contextual retrieval (Sept 2024):** top-20 retrieval failure rate fell from **5.7% to 3.7% (−35%)** with contextual embeddings, to **2.9% (−49%)** with contextual embeddings + contextual BM25, and by **−67%** with reranking added. The metric is narrow (single golden chunk), and the reductions are relative. — [Anthropic engineering](https://www.anthropic.com/engineering/contextual-retrieval); [critique](https://medium.com/almond-ai/responding-to-anthropics-contextual-retrieval-for-rag-apps-why-context-is-not-all-you-need-af503985aa55)
- **Cross-encoder CPU cost (ms-marco-MiniLM-L-6-v2):** Qdrant measured per-document p99 of **1.20 ms (cross-encode-rs), 1.64 ms (fastembed), 1.72 ms (sentence-transformers)**, and **36 ms p99 per request**, on an M4 Max using 14 cores. — [Qdrant blog](https://qdrant.tech/blog/oxidizing-cross-encoders/)
- Metarank reports **about 740 ms for 100 documents**, hardware unstated. — [Metarank docs](https://github.com/metarank/metarank/blob/stabledoc/doc/guide/search/cross-encoders.md)
- A user reports **6–7 s** to rerank 3000 candidates. — [HF discussion](https://huggingface.co/cross-encoder/ms-marco-MiniLM-L-6-v2/discussions/5)
- Vendor marketing claims under 10 ms per query, with unspecified batch size. — [AWS Marketplace](https://aws.amazon.com/marketplace/pp/prodview-ixdwjbmfr4tdm) (treat as unreliable)

### Inferences
- Linear extrapolation from Qdrant's per-document p99 gives about **60 ms for top-50** with a well-optimized Rust or ONNX runtime on a high-end laptop CPU. Filenames are much shorter than passages (about 10–20 tokens versus 100–300), and cost scales with sequence length, so real cost on filename pairs is probably lower. Low-end laptops could be 3–10x slower. That is still far beyond a near-instant keystroke budget (a few ms). If used at all, a reranker fits only on debounce or on "Enter", not on every keystroke. (Extrapolation; not measured.)
- Hybrid gains are reported over BM25 on *passage* corpora where vocabulary mismatch is common. For filename known-item queries, the lexical side is likely to dominate. Lexmoryn's anecdotal finding (RRF below dense-only) shows fusion can also hurt, so the fusion weight must be tuned on filename-specific labelled queries. A CC weight is cheap to tune (Bruch et al.).
- RRF's common default is k=60. Elastic used k=20, and Bruch shows sensitivity to k, so k should be treated as a tunable rather than fixed.

### Gaps
- I found no published hybrid-fusion numbers on filename or path corpora. I found no Vespa, Weaviate or OpenSearch hybrid numbers in this pass (not searched for lack of budget). The original RRF paper (Cormack et al. 2009, k=60) was not fetched.

## Q4. What do users actually do in file explorers and desktop search?

### Takeaway
People overwhelmingly **navigate** to files (about 56–68% of retrievals) and **search** only about 4–15% of the time, mostly as a last resort. Better search engines barely change this. When people do search, queries are very short (about 1.6 words in Stuff I've Seen), are known-item re-finding, and rely on remembered attributes (name fragments, date, type), not topical concepts. This makes the realistic payoff of semantic filename search narrow.

### Cited Findings
- **Bergman et al. (ACM TOIS 2008):** self-reported **navigation 56–68% vs search 4–15%** of file retrievals. The study covered a longitudinal comparison of Google Desktop vs Windows XP search over about 7 months, and a Spotlight vs Sherlock study with about 519 participants. Improved search engines had a "limited and inconsistent" effect on search use and did not change filing habits. Search is a last resort when users forget the location. — [CiNii record](https://cir.nii.ac.jp/crid/1360855568725033728); [Tel Aviv Univ PDF](https://www.tau.ac.il/education/muse/publications/101.pdf)
- **Hyper-searchers (Aslib J. 2021):** search frequency follows a skewed, long-tailed distribution, and a minority search far more often. — [MMU e-space PDF](https://e-space.mmu.ac.uk/627576/1/10-1108_AJIM-08-2020-0250-1.pdf)
- **Fitchett & Cockburn**, "An empirical characterisation of file retrieval" (IJHCS, Feb 2015), is a longitudinal *logged* study, not self-report. It confirms that search is a method of last resort. — [BL record](https://eld.bl.uk/catalog/100055984745_0x000001); [Fitchett thesis](https://ir.canterbury.ac.nz/handle/10092/8968)
- **Stuff I've Seen (Dumais et al., SIGIR 2003; Test-of-Time award):** queries were very short, **about 1.6 words**. Searched items were **76% email, 14% web pages, 10% files**. **53% of searches targeted items more than a month old**. People remember many attributes of the item, and seldom only its general topic. Date was by far the most-used sort, even for users whose default was rank. — [Dumais slides (NUIM)](https://www.cs.nuim.ie/~lkelly/DS2010/SusanDumaisPresentation.pdf); [SIS paper PDF](https://www.cs.odu.edu/~sampath/courses/w17/cs599/papers/SISCore-SIGIR2003-Final.pdf) (figures come from slides; check against the paper)
- **Teevan et al. (CHI 2004), "The Perfect Search Engine Is Not Enough":** even when users knew exactly what they wanted, they "orienteered" in small local steps using contextual meta-information rather than issuing a full keyword query. — [MSR](https://www.microsoft.com/en-us/research/publication/perfect-search-engine-not-enough-study-orienteering-behavior-directed-search/); [PDF](https://people.csail.mit.edu/teevan/work/publications/papers/chi04.pdf)

### Inferences
- The dominant file-search query is a 1–2-word fragment of a remembered filename, often with a date or type constraint. Substring or fuzzy matching plus recency and frequency ranking serves this better than embeddings. Semantic search is most plausibly useful for the long-tail "I forgot the name but know the topic" case, which these studies suggest is a minority.
- Fast navigation (the current Filex focus) matches the documented majority behaviour. Semantic search is a secondary, opt-in path, which is consistent with the project's Phase 3 gating.

### Gaps
- I found no modern (2020s) telemetry on Windows Search or Spotlight query mix, query lengths, or what share of queries are conceptual versus name fragments. The SIS figures are over 20 years old and email-dominated.
- I found no study measuring how often users remember a file's topic but not any name token, which is the exact case where filename embeddings would add value.

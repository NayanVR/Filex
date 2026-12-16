# Content indexing throughput: local embedding, extraction, power and battery cost (research as of 2026-12-16)

> Method note: page fetching (WebFetch) was blocked in this session. qdrant.tech, discuss.huggingface.co and pymupdf.readthedocs.io failed DNS, so every finding below comes from search-engine result summaries of the cited URLs, not from reading the full pages. Treat exact figures as "reported by the cited page, not re-verified against the full text." Where a number comes from a third-party summary of a primary source, that is flagged.

## 1. Measured embedding throughput by hardware and backend

### Takeaway
Very few clean, like-for-like public benchmarks exist for small embedding models on consumer hardware. The usable data points put a small model (MiniLM/bge-small, about 22–33M params) at roughly **90–370 chunks/s on a laptop CPU or Apple GPU**, **about 550–770 inferences/s at 128 tokens on a Snapdragon X Elite NPU**, and **about 2,000+ docs/s on a desktop RTX 4090** (weakly sourced). A 300M-class model such as EmbeddingGemma is roughly an order of magnitude slower.

### Cited Findings
**Apple Silicon**
- FastEmbed 0.10 (Qdrant) added a Core ML path for Apple GPUs. On an **M2 Max**, batched text embedding was **~4.4–4.5x faster than its CPU path** (geometric mean, 12–19 models). **Single queries were 0.9x of CPU**, so the GPU is slower for one-off query embedding. The same post reports bge-small at **2,244 FiQA docs/s on an NVIDIA L4** (up from 637 in fastembed 0.9.1). — [Qdrant fastembed 0.10 blog](https://qdrant.tech/blog/fastembed-0.10.x/)
- A single user report on a **16 GB Apple M4** using PyTorch MPS measured **bge-small-en-v1.5 at 366 chunks/s** and **bge-large-en-v1.5 at 34 chunks/s** (chunk length not documented). — [HF forum thread](https://discuss.huggingface.co/t/best-local-embedding-model-for-job-posting-search-on-a-16-gb-m4-mac/183201)
- Luxical paper (arXiv 2512.09015, Datology AI, Dec 2025): end-to-end embedding of 100k FineWeb docs on an **Apple M4 Max CPU** and an **NVIDIA A10G**, tokenization included. Third-party summary figures: **MiniLM-L6-v2 at ~90 docs/s on CPU and ~700 docs/s on GPU**, **Qwen3-Embedding-0.6B at ~5 docs/s on CPU and ~200 on GPU**, and Luxical-One (lexical-dense, not a transformer) at ~6,000 docs/s on CPU. These numbers come from an Emergent Mind summary and were not checked against Figure 3. — [arXiv 2512.09015](https://arxiv.org/pdf/2512.09015); [Emergent Mind summary](https://www.emergentmind.com/papers/2512.09015)
- Apple's "Deploying Transformers on the Apple Neural Engine" (ml-ane-transformers, DistilBERT case study) claims **up to 10x lower latency and 14x lower peak memory** at seq len 512 and batch 8 versus the unoptimized baseline, and **2.84x** at seq len 128, batch 1. Latency stays roughly flat across seq lens 32/64/128 at batch 1 because memory fetches dominate. These are vendor claims, and the model must be rewritten (Conv2d layout, split einsum) to get them. — [Apple ML Research](https://machinelearning.apple.com/research/neural-engine-transformers); [ml-ane-transformers README](https://raw.githubusercontent.com/apple/ml-ane-transformers/main/README.md); [PyPI ane-transformers](https://pypi.org/project/ane-transformers)
- MLX benchmarks that turned up cover LLM decode only (e.g., ~230 tok/s on an M2 Ultra), not encoder embeddings. — [arXiv 2511.05502](https://arxiv.org/pdf/2511.05502)

**Qualcomm Snapdragon X NPU (vendor-published, Qualcomm AI Hub)**
- all-MiniLM-L6-v2 ("MiniLM-v2"), **128-token input, batch 1**: **1.769 ms (float ONNX, NPU)**, 1.788 ms (w8a8 ONNX), and **1.302 ms (QNN DLC)** on **Snapdragon X Elite**. On **Snapdragon X2 Elite** it is **0.774 ms (float ONNX)**. The model is 22.7M params, 86.7 MB float, ~149 MB peak memory. One AI Hub page simultaneously says "not supported on any chipset", so the support status is inconsistent. — [HF qualcomm/MiniLM-v2](https://huggingface.co/qualcomm/MiniLM-v2); [AI Hub MiniLM-v2](https://aihub.qualcomm.com/compute/models/minilm_v2)

**Intel NPU / OpenVINO**
- No published bge/MiniLM embedding throughput was found for the Lunar Lake or Meteor Lake NPU. Intel's NPU numbers cover LLM generation (MLPerf Client v0.6: 18.55 tok/s) and vision/speech models. — [Intel newsroom](https://newsroom.intel.com/client-computing/intel-achieves-first-only-full-npu-support-mlperf-client-v0-6-benchmark); [Intel Performance Index](https://edc.intel.com/content/www/it/it/products/performance/benchmarks/intel-core-ultra-processors-series-2_2/)
- On Xeon CPUs, the JamAI Base team reports that OpenVINO was **~3x faster than ONNX Runtime** for bge-m3. This is server hardware. — [Intel community blog](https://community.intel.com/t5/Blogs/Tech-Innovation/Artificial-Intelligence-AI/Beyond-GPUs-Why-JamAI-Base-Moved-Embedding-Models-to-Intel-Xeon/post/1650850)
- Intel's LiteRT post shows EmbeddingGemma on the NPU via OpenVINO on a Core Ultra 7 355 (Panther Lake), but the excerpt gave no throughput. — [Intel LiteRT article](https://www.intel.com/content/www/us/en/developer/articles/community/litert-unlocks-core-ultra-npu-performance-for-aipc.html)

**CPU backends (sentence-transformers)**
- sentence-transformers v3.2 added ONNX and OpenVINO backends. It claims a **2–3x speedup**, and **~2.5x on CPU at a 0.4% accuracy cost** (ONNX, optimized/quantized), across models rather than per model. The GPU fp16 setup gets the highest median speedup, 3.87x over fp32. — [sbert.net efficiency docs](https://sbert.net/docs/sentence_transformer/usage/efficiency.html); [v3.2.0 release notes](https://newreleases.io/project/github/huggingface/sentence-transformers/release/v3.2.0)
- Static embeddings (a lookup table, not a transformer) are claimed to be ~**500x faster on CPU** at a **10–20% quality cost**. — [v3.2.0 release notes / sbert](https://newreleases.io/project/github/huggingface/sentence-transformers/release/v3.2.0)

**NVIDIA consumer GPUs**
- **bge-small at 2,326 docs/s on one RTX 4090** (FastEmbed, ONNX Runtime GPU, 2 workers). This is a tutorial with no methodology, so treat it as weak. — [markaicode FastEmbed tutorial](https://markaicode.com/tutorial/fastembed-tutorial-production-setup-guide/)
- bge-large: **8,500 docs/s on a 4090** (io.net FAQ, no batch size or engine given). **~2,500 req/s on an RTX 3090** and **4,700/s on an RTX 5090 at batch 256** (GigaGPU). Both are vendor marketing. — [io.net FAQ](https://io.net/p/faq-how-do-i-run-embedding-models-at-scale-for-rag-pipelines); [GigaGPU](https://gigagpu.com/?p=30014)
- TEI is ~1.5x faster than vLLM for bge-large in bulk mode and ~4.4x faster (median) for MiniLM-L6-v2. — [Runpod GPU embedding benchmark](https://www.runpod.io/blog/gpu-embedding-workloads-benchmark)

**llama.cpp / Ollama**
- Jina reports **~4,000 tok/s for a 3B decoder embedding model on an L4** via llama.cpp, close to the ceiling. Stock `llama-embedding` is not recommended for bulk work. No nomic-embed or bge-small llama.cpp numbers were found. — [Jina: optimizing GGUFs for decoder-only embedding models](https://jina.ai/news/optimizing-ggufs-for-decoder-only-embedding-models)

**EmbeddingGemma (308M)**
- Google's vendor claim is **<15 ms per embedding at 256 input tokens on EdgeTPU** and **<200 MB RAM with QAT quantization**. Current docs say "<22 ms" without a token count. The docs also now list **EmbeddingGemma 2 (740M, multimodal)**, with the 308M model as the previous version. — [Google Developers Blog](https://developers.googleblog.com/en/introducing-embeddinggemma/); [ai.google.dev EmbeddingGemma](https://ai.google.dev/gemma/docs/embeddinggemma); [InfoQ](https://www.infoq.com/news/2025/09/embedding-gemma)

### Inferences
- **Snapdragon NPU derived rate:** 1.3–1.8 ms per 128-token inference is **~550–770 chunks/s at 128 tokens**, batch 1. At 256–512 tokens the cost grows by at least 2–4x (the FFN is linear in length, attention quadratic), so expect roughly **150–350 chunks/s** for 256–512-token chunks. This is extrapolated, not measured.
- **EmbeddingGemma on EdgeTPU:** <15 ms per 256-token chunk is at most ~67 chunks/s. It is ~13x more parameters than MiniLM, so on a laptop CPU it would likely be roughly 10x slower than MiniLM.
- **Apple GPU only pays off for bulk work:** the fastembed Core ML data (4.5x batched, 0.9x single query) suggests bulk indexing should go to the GPU or ANE, while query-time embedding should stay on the CPU.
- **"Docs/s" is not "chunks/s":** the Luxical docs/s figures likely truncate each FineWeb doc at the model's max length (256 tokens for MiniLM), so they are roughly chunks/s at 256 tokens.

### Gaps
- No clean x86 laptop CPU (AVX2 vs AVX-512, e.g. Ryzen 7840U, Core Ultra) numbers for MiniLM or bge-small were found.
- No measured throughput was found for Intel NPU embeddings, DirectML embeddings, candle Metal embeddings, MLX encoder embeddings, Ollama nomic-embed on consumer GPUs, or Infinity.
- The full fastembed 0.10 tables were not readable here, so per-model M2 Max absolute numbers are missing.

## 2. Power draw, battery/thermal impact, and how background indexers throttle

### Takeaway
Apple-Silicon package power under sustained compute runs from a few watts up to ~20 W (base/Pro class). The ANE runs at low single-digit watts in anecdotal measurements. All three OSes offer a "background" scheduling tier: macOS background QoS (E cores only), Windows EcoQoS (Microsoft claims up to 90% lower CPU power), and Linux nice/ioprio. Microsoft's own Copilot+ semantic indexer is expensive enough that Microsoft recommends plugging in for the first pass, and users report it remaining incomplete after a night.

### Cited Findings
- A study of Apple M-series SoCs measured CPU and GPU power **from a few W up to ~20 W**, with similar values for the CPU and GPU. — [arXiv 2502.05317 "Apple vs. Oranges"](https://arxiv.org/html/2502.05317v1)
- `powermetrics` reports per-domain averaged power (CPU, GPU, ANE) in mW, but not total system power. One Apple Developer Forums thread reports a large gap between powermetrics GPU power and SMC system DC power on an M4 Max. — [Eclectic Light: estimating energy use](https://eclecticlight.co/2023/11/07/estimating-energy-use-for-apple-silicon-chips/); [Apple Developer Forums](https://developer.apple.com/forums/thread/819927)
- The M4 Max CPU alone peaks at ~48 W (TechRadar headline), and the GPU and memory dominate full-chip power. — [TechRadar](https://www.techradar.com/pro/where-apple-spends-its-power-m4-max-cpu-consumes-just-48w-why-the-gpu-and-memory-system-define-the-true-cost-of-your-macbook-pro)
- **ANE power (anecdotal):** powermetrics showed **~1–2.8 W on the ANE** during a DistilBERT Core ML experiment with tiny inputs. — [anentropic/experiments-coreml-ane-distilbert](https://github.com/anentropic/experiments-coreml-ane-distilbert)
- **macOS QoS:** threads at background QoS (9) are confined to E cores and are **not promoted to P cores even when the P cores are idle**. Almost all Spotlight indexing runs this way. mediaanalysisd (image analysis) is the exception and may use P cores. mds_stores compresses the extracted text before adding it to the index. — [Eclectic Light: Spotlight indexing, Feb 2026](https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/); [Eclectic Light: What is QoS](https://eclecticlight.co/2025/05/09/what-is-quality-of-service-and-how-does-it-matter/)
- **User complaints:** a MacRumors thread reports mds_stores at **80–99% CPU** during reindexing, at background QoS, plus contention with fileproviderd for I/O. This is a user diagnosis. — [MacRumors](https://forums.macrumors.com/threads/severe-spotlight-reindexing-problems-root-cause.2480836/)
- **Windows EcoQoS:** Microsoft reports **CPU power reductions "as much as 90%"** (an initial assessment, a best case). It is intended for "background services, updaters, sync engines, indexing services". **Windows 11 Search indexing uses EcoQoS.** Task Manager's Efficiency mode sets low base priority plus EcoQoS. — [Microsoft DevBlogs: Introducing EcoQoS](https://devblogs.microsoft.com/sustainable-software/introducing-ecoqos/); [Efficiency mode post](https://devblogs.microsoft.com/performance-diagnostics/reduce-process-interference-with-task-manager-efficiency-mode/); [Microsoft Learn: minimizing background work](https://learn.microsoft.com/en-ca/windows/apps/performance/power)
- **Copilot+ semantic indexing:** Microsoft attributes it to the "40+ TOPS NPU". The initial pass is described as expensive in battery, storage I/O and CPU/NPU, and **Microsoft recommends plugging in during initial indexing**. A PCMag reviewer reported that only **about half the files were indexed after leaving the PC on and charging overnight**. It covers only local files in user-controlled locations and file types, and sources disagree on whether it can be disabled. — [Windows Insider blog, Jan 2025](https://blogs.windows.com/windows-insider/2025/01/17/previewing-improved-windows-search-on-copilot-pcs-with-windows-insiders-in-the-dev-channel); [WindowsForum thread](https://windowsforum.com/threads/windows-introduces-on-device-semantic-indexing-for-copilot-pc-search.403164/); [Windows Central how-to](https://www.windowscentral.com/software-apps/windows-11/how-to-get-started-with-semantic-indexing-on-windows-11); [The Register](https://www.theregister.com/2025/01/20/microsoft_unveils_windows_search_improvements/)

### Inferences
- **Energy per corpus (derived; the battery size is an assumption):** at a sustained 10–20 W package power, a 1-hour embedding run costs 10–20 Wh. That is ~15–40% of a typical 50–70 Wh laptop battery (assumed size, not sourced). On the ANE or NPU at ~1–3 W it would be a few Wh, but only if the model actually runs there. The NPU rate above is a vendor number.
- **Background QoS slows indexing:** confining work to E cores with macOS background QoS or EcoQoS can easily make wall-clock indexing several times longer than the raw throughput numbers in §1. Those numbers are full-speed, foreground measurements.
- **The product evidence says "AC power, deferrable, resumable":** Microsoft, with first-party NPU access, still gates on AC power and does not finish overnight in at least one review.

### Gaps
- No measured watts were found for x86 laptop package power during embedding inference, and no notebookcheck measurements specific to embeddings.
- No independent measurement of EcoQoS savings on an indexing workload was found.
- No measured ANE watts at realistic batch sizes for an embedding model were found.
- No Linux-specific data on nice/ioprio was found, beyond the fact that these are the available mechanisms.

## 3. Typical personal corpus sizes

### Takeaway
Only old Microsoft Research file-system studies were found. They give file counts per file system (30K growing to 90K over 2000–2004) but no "document text bytes per user". Corpus text volume has to be assumed.

### Cited Findings
- In a 1999 study of 10,568 file systems on 4,801 Windows PCs at Microsoft, there were 140M files totaling 10.5 TB. — [Douceur & Bolosky, SIGMETRICS 1999](https://www.microsoft.com/en-us/research/wp-content/uploads/1999/01/Sigmetrics1999.pdf)
- A five-year study of 63,398 file systems found that the mean number of files per file system grew from **~30K to ~90K** (2000–2004). — [Agrawal et al., FAST 2007](https://www.usenix.org/legacy/events/fast07/tech/full_papers/agrawal/agrawal_html/index.html)

### Inferences
- **Working assumption (not sourced):** 10k–100k indexable documents, averaging ~10 KB of extracted text each, is about **~2.5k tokens per document**. At 400-token chunks with ~10% overlap, that is ~6–7 chunks per document. Total chunks are then **60k (10k docs)**, **~300k (50k docs)** and **~600–700k (100k docs)**. Long PDFs dominate, so a handful of 300-page PDFs can equal thousands of notes.
- **Whole-corpus embedding time (derived from §1; extraction excluded):**

| Hardware / model (source in §1) | Rate used | 60k chunks | 300k chunks | 650k chunks |
|---|---|---|---|---|
| M4 Max CPU, MiniLM (Luxical, ~256-token docs) | ~90/s | ~11 min | ~56 min | ~2.0 h |
| M4 GPU via MPS, bge-small (user report) | ~366/s | ~3 min | ~14 min | ~30 min |
| Snapdragon X Elite NPU, MiniLM (extrapolated to 256–512 tokens) | ~150–350/s | 3–7 min | 14–33 min | 31–72 min |
| EmbeddingGemma 308M on EdgeTPU (vendor <15 ms) | ~67/s | ~15 min | ~75 min | ~2.7 h |
| Qwen3-Embedding-0.6B on M4 Max CPU (Luxical) | ~5/s | ~3.3 h | ~17 h | ~36 h |
| RTX 4090, bge-small (weak source) | ~2,300/s | <1 min | ~2 min | ~5 min |

  These are full-speed rates. With background QoS or EcoQoS throttling, and with contention from user work, expect several times longer.

### Gaps
- No published telemetry was found on the number of documents (PDF/Office/MD) or the extracted text bytes per user. No Spotlight or Windows Search index-size statistics were found.

## 4. Text extraction and OCR cost

### Takeaway
Born-digital PDF text extraction is cheap, at roughly **1–3 ms/page with PDFium**, so extraction is small next to embedding. **OCR costs ~0.17–4.5 s/page on CPU**, two to three orders of magnitude more, and would dominate any pipeline that includes scanned documents.

### Cited Findings
- **pypdfium2:** ~706 ms for a 520-page academic PDF on an Apple M-series machine, about **1.4 ms/page**. — [rpdfium raw-text benchmark](https://retsef.github.io/rpdfium/benchmarks/raw-text)
- **LiteParse (patched PDFium fork):** averages **2.8 ms/page** with OCR off (vendor blog, Sept 2026). — [LlamaIndex blog](https://www.llamaindex.ai/blog/liteparse-updates-september-2026)
- **Invoices (per file):** **pdftotext/poppler at 20.6 ms/file** versus **pdfium at 4.2 ms/file**, but pdfium matched fewer fields (42.9% vs 85.9%). Speed and extraction quality trade off. — [invoice2data backend benchmark](https://invoice2data.readthedocs.io/latest/backend-benchmark.html)
- PyMuPDF docs claim MuPDF is ~3x faster than Xpdf (old data, no per-page figure surfaced). — [PyMuPDF performance appendix](https://pymupdf.readthedocs.io/en/latest/app4.html)
- **OCR on CPU:** **Tesseract median 0.168 s/page** versus **PaddleOCR 4.46 s/page** (invoices). Another comparison found **Tesseract 5.5 at 0.77 s/page** and **PaddleOCR at 4.85 s/page**. Single-core: Tesseract 751 ms, PP-OCR tiny 773 ms. All are blog or vendor benchmarks. — [Hivenet](https://www.hivenet.com/post/paddleocr-vs-tesseract-invoice-ocr); [Codesota](https://codesota.com/ocr/paddleocr-vs-tesseract); [arXiv 2611.38018](https://arxiv.org/pdf/2611.38018)
- Spotlight already extracts and compresses file text in mds_stores. — [Eclectic Light](https://eclecticlight.co/2026/02/10/in-the-background-spotlight-indexing/)

### Inferences
- **Extraction time (derived):** 20k PDFs × 10 pages = 200k pages. At 1.4–2.8 ms/page that is **~5–10 min single-threaded**. Embedding the resulting ~300k chunks takes ~15–60 min on laptop accelerators or CPU, so extraction is ~10–20% of the non-OCR time. File I/O and DOCX unzip/XML parsing are not measured here.
- **OCR time (derived):** the same 200k pages OCR'd at 0.17–0.77 s/page take **~9–43 CPU-hours**, about **100x the embedding cost**. This supports the Phase 3 note that OCR is the expensive part.

### Gaps
- No measured per-file cost of DOCX/XLSX/PPTX text extraction was found.
- No Rust-native `pdf-extract` or `lopdf` timings were found.
- No head-to-head of PDFium, MuPDF and poppler on the same corpus was found. The udoc benchmark page says "numbers coming soon".

## 5. Chunking, vector counts, and storage per vector

### Takeaway
Storage is arithmetic. A 384-dim fp32 vector is 1.5 KB, so ~300k chunks need ~460 MB at fp32, ~115 MB at int8 and ~14 MB as binary. Vector storage, not the model, dominates on-disk size at 100k-document scale.

### Cited Findings
- all-MiniLM-L6-v2 is 22.7M params and 86.7 MB in float. Qualcomm's profile uses 128-token inputs. — [HF qualcomm/MiniLM-v2](https://huggingface.co/qualcomm/MiniLM-v2)
- EmbeddingGemma is 308M params and runs in under 200 MB of RAM when quantized. — [Google Developers Blog](https://developers.googleblog.com/en/introducing-embeddinggemma/)

### Inferences
- **Bytes per vector (arithmetic):** dims × bytes. At 384 dims (MiniLM, bge-small): fp32 1,536 B, int8 384 B, binary 48 B. At 768 dims (nomic-embed, EmbeddingGemma): fp32 3,072 B, int8 768 B, binary 96 B.
- **Corpus storage (arithmetic, 384-dim):** 60k chunks is ~92 MB at fp32. 300k is ~460 MB at fp32 / 115 MB at int8. 650k is ~1.0 GB at fp32 / 250 MB at int8. Add the ANN graph overhead (e.g., HNSW links) on top. That overhead was not sourced here.
- **Chunk size versus vector count:** halving the chunk size from 512 to 256 tokens roughly doubles the vector count and storage. Throughput per token rises somewhat because attention is shorter.

### Gaps
- No sourced figures were found for HNSW or other ANN index overhead per vector, or for chunk-count distributions from real personal corpora.

## 6. Cross-platform Rust inference options

### Takeaway
`ort` (ONNX Runtime) is the only Rust option with a single API across CoreML, DirectML, CUDA, OpenVINO and QNN. Its prebuilt binaries cover only some execution providers, the rest need a slow source build, and the native library is tens of MB unless reduced. Pure-Rust alternatives (tract, candle, the oxionnx/ort-candle/ort-tract backends) avoid C++ but were not shown to have NPU support.

### Cited Findings
- **ort execution providers:** older docs say only CUDA and TensorRT are downloadable prebuilt, and Microsoft does not ship prebuilt binaries for the other EPs. The `coreml` and `directml` features enable those EPs, and other EPs require building ONNX Runtime from source. The "compile" strategy is "extremely slow", so the "system" strategy is recommended. A minimal-build option "drastically reduces binary size". — [docs.rs ort 1.14](https://docs.rs/crate/ort/1.14.0-alpha.0/source/README.md); [docs.rs ort 1.16.3 EPs](https://docs.rs/crate/ort/1.16.3/source/src/execution_providers.rs)
- A downstream project page states "Windows: all builds include the DirectML EP; macOS: all builds include the CoreML EP". That is a project's own packaging. — [usls / ort docs via search](https://docs.rs/crate/usls/0.1.9)
- ort 2.0 is at **rc.12–rc.13** (not 1.0-stable as of the search). It has an `ep` module and alternative backends **ort-candle** and **ort-tract**. — [docs.rs ort 2.0.0-rc.12](https://docs.rs/crate/ort/latest/source/src/ep/mod.rs); [docs.rs ort 2.0.0-rc.13](https://docs.rs/crate/ort/2.0.0-rc.13/source/src/compiler.rs)
- **oxionnx** is a pure-Rust ONNX engine with "zero C/C++ dependencies". — [docs.rs oxionnx](https://docs.rs/crate/oxionnx/0.1.1/source/src/execution_providers.rs)
- **ONNX Runtime size:** an arm64 `.so` built with operators reduced to one transformer's set shrank from **~27 MB to ~11 MB uncompressed** (~9.9 MB to 4.2 MB compressed). A MinSizeRel aarch64 1.18 package zip is 3.98 MB. Minimal builds only load the ORT-format model. — [capacitor-onnx reduced build notes](https://raw.githubusercontent.com/cantoo-scribe/capacitor-onnx/HEAD/docs/reduced-onnx.md); [ONNX Runtime custom build docs](https://onnxruntime.ai/docs/build/custom.html); [HF onnxruntime-libs](https://huggingface.co/csukuangfj/onnxruntime-libs/blob/1b2e8efab1348225a1874f028d17fff774017167/onnxruntime-linux-aarch64-glibc2_17-MinSizeRel-1.18.0.zip)
- **Qualcomm NPU via ONNX:** AI Hub publishes MiniLM as both ONNX (via the QNN EP) and QNN DLC. QNN DLC was ~26% faster (1.30 vs 1.77 ms). — [HF qualcomm/MiniLM-v2](https://huggingface.co/qualcomm/MiniLM-v2)
- Apple's ANE requires Core ML with ANE-friendly model rewrites for its best results, so a generic ONNX-to-CoreML-EP path may not get them. — [Apple ML Research](https://machinelearning.apple.com/research/neural-engine-transformers)

### Inferences
- A realistic Filex Phase-3 stack would be `ort` with a per-OS EP: CoreML on macOS, DirectML or QNN on Windows (depending on the SoC), and CPU/OpenVINO on Linux. Expect +10–30 MB of native library per platform before model weights: ~90 MB for MiniLM fp32, ~23 MB for int8 (arithmetic from 22.7M params), and ~300 MB+ for EmbeddingGemma.
- Per CLAUDE.md, the daemon is the natural host, but it is also headless and long-running, so EcoQoS or background QoS and AC-power gating matter more than peak throughput.

### Gaps
- No measured binary sizes were found for stock `ort` 2.x per EP, for candle with Metal/CUDA, for burn or for tract.
- No maturity or known-issue reports (e.g., CoreML EP op fallbacks, DirectML deprecation status) were verified in this session.
- No llama.cpp Rust-binding (llama-cpp-2) embedding numbers were found.

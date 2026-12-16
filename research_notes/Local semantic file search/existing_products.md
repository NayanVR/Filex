# Existing products: local / personal semantic file search (architecture, resources, shortfalls)

Research date: 2026-12-16. Method note: this session's network let web search through but blocked direct fetches of cursor.com, forum.cursor.com and blogs.windows.com (DNS refused), so some primary pages were seen only as search snippets. Claims seen only that way are marked **[snippet]**. Everything else was confirmed on the page itself, or comes from vendor docs and issue trackers surfaced in search. **Measured** numbers (independent tests, user measurements) are kept separate from **vendor/marketing** claims.

## Q1. What models and hardware do they use, and what file types and how much content per file do they embed?

### Takeaway
The OS vendors (Microsoft, Apple) put semantic file search on dedicated hardware, which means NPU-gated, platform-gated and opaque. The open-source and app-level tools nearly all use a small CPU sentence-embedding model (all-MiniLM-L6-v2 class, roughly 25 MB) with an embedded vector store (LanceDB) and chunked text. None of them embeds file names alone, so the text-extraction pipeline is the real cost.

### Cited Findings
**Windows 11 "improved Windows Search" (Copilot+ PCs)**
- Adds semantic indexing alongside the traditional indexer, so the File Explorer search box, the taskbar search box and Settings match by meaning. Microsoft's example is that "pasta" also finds lasagna photos — [Windows Insider blog, 2025-01-17](https://blogs.windows.com/windows-insider/2025/01/17/previewing-improved-windows-search-on-copilot-pcs-with-windows-insiders-in-the-dev-channel) [snippet]; [Microsoft learning center](https://www.microsoft.com/en-us/windows/learning-center/find-files-fast-with-improved-search)
- Hardware: Copilot+ PC with an NPU of 40 TOPS or more — [ASUS FAQ](https://www.asus.com/support/faq/1056066/); [The Register, 2025-01-20](https://www.theregister.com/2025/01/20/microsoft_unveils_windows_search_improvements/)
- Rollout: Dev Channel preview Jan 2025 on Snapdragon first, with AMD and Intel Copilot+ "coming soon" — [Windows Central](https://www.windowscentral.com/hardware/laptops/qualcomm-snapdragon-pcs-first-to-get-long-awaited-semantic-search-in-latest-windows-11-insider-update); [The Register](https://www.theregister.com/2025/01/20/microsoft_unveils_windows_search_improvements/)
- File types (Microsoft Learn list): documents .txt, .pdf, .docx, .doc, .rtf, .pptx, .ppt, .xls, .xlsx, plus image formats. Microsoft says the list "might expand over time" — [Microsoft Learn training module](https://learn.microsoft.com/en-us/training/modules/improved-windows-search/2-explain-improved-windows-search)
- Scope: only files saved locally in indexed locations. Cloud OneDrive content was handled separately at launch — [Insider blog](https://blogs.windows.com/windows-insider/2025/01/17/previewing-improved-windows-search-on-copilot-pcs-with-windows-insiders-in-the-dev-channel) [snippet]
- On by default. Users can exclude locations and file types in Windows search privacy settings. Index data stays on the device and works offline — [ASUS FAQ](https://www.asus.com/support/faq/1056066/); [Microsoft learning center](https://www.microsoft.com/en-us/windows/learning-center/find-files-fast-with-improved-search)
- Microsoft recommends keeping the PC plugged in until initial indexing completes — [PCMag hands-on via Yahoo](https://tech.yahoo.com/computing/articles/semantic-search-makes-copilot-pc-140000240.html)

**Windows Recall**
- Copilot+ PCs only (40+ TOPS NPU). PCWorld noted that even Intel Core Ultra 200 (Arrow Lake) desktop chips lack an NPU strong enough to run it — [PCWorld](https://www.pcworld.com/article/2739587/windows-recall-is-too-risky-for-your-copilot-pc-turn-it-off-now.html)
- Architecture after the 2024 redesign: snapshots and their associated "vector database" are always encrypted, storage services run in a VBS Enclave, and each snapshot has its own key protected inside the enclave — [Microsoft, "Update on Recall security and privacy architecture", 2024-09-27](https://blogs.windows.com/windowsexperience/2024/09/27/update-on-recall-security-and-privacy-architecture/)

**Apple Spotlight / Core Spotlight**
- WWDC24 "Support semantic search with Core Spotlight": apps donate `CSSearchableItem`s, the title and text content go into a semantic index, and the index is "completely local and private" — [WWDC24 session 10131](https://developer.apple.com/videos/play/wwdc2024/10131/)
- WWDC26 session 246 "LLM search using Core Spotlight" introduces `SpotlightSearchTool`, which lets a language model query an app's Core Spotlight index (iOS, iPadOS, macOS, visionOS). Apps must still donate content — [WWDC26 session 246](https://developer.apple.com/videos/play/wwdc2026/246/)
- Reported mid-2026: Apple said it had "rebuilt the search infrastructure that powers key features like Spotlight, Photos, and Mail" on its next-generation platforms. Seen only secondhand — [Michael Tsai blog, 2026-07-02](https://mjtsai.com/blog/2026/07/02/golden-gate-spotlight/)
- Spotlight's own indexer is a metadata-plus-content importer pipeline (mdworker importers; mds_stores manages the store) — [OSXDaily, 2026-05-29](https://osxdaily.com/2026/05/29/fix-mds_stores-on-mac-using-excess-memory-cpu/)

**Microsoft 365 Copilot (cloud, enterprise)**
- The "semantic index" is a vectorized index built from Microsoft Graph content, generated for users with a paid M365 Copilot licence — [Microsoft Learn: Semantic index for Copilot](https://learn.microsoft.com/en-us/microsoftsearch/semantic-index-for-copilot)
- Google Drive comes in through a connector that keeps Drive ACLs. Drive comments and replies are not indexed — [Microsoft Learn: Google Drive connector](https://learn.microsoft.com/en-us/MicrosoftSearch/google-drive-overview)

**Raycast / Alfred**
- Raycast File Search does not build its own index. It "uses your operating system's built-in search index (Spotlight on macOS, Windows Search on Windows)" and works only when that index is healthy. It matched on file name, and the macOS v0.67 changelog (2026) added content search for text documents — [Raycast manual: File Search](https://manual.raycast.com/file-search); [Raycast changelog 0.67](https://www.raycast.com/changelog/macos/0-67.md)
- AI layer: `@file-search` / `@finder` AI extensions let AI Chat query that index in natural language. This is LLM tool-use over a lexical index, not embeddings — [Raycast manual](https://manual.raycast.com/file-search)
- Third-party semantic extensions: "Semantic File Search" requires Apple silicon, macOS 26+ and a separately installed "Semantic Search Engine 0.7.2". "Local Content Search" embeds content locally with EmbeddingGemma, and a separate macOS service keeps the index current — [Raycast store: semantic-file-search](https://www.raycast.com/nik_ustinovich/semantic-file-search); [Raycast store: local-content-search](https://www.raycast.com/sushil/local-content-search)
- Alfred: no evidence found of built-in semantic search. It relies on the Spotlight metadata index (see Gaps).

**Everything (voidtools), the lexical baseline**
- No content or semantic indexing. It indexes NTFS file names, and the whole database is held in RAM — [voidtools forum](https://voidtools.com/forum/viewtopic.php?p=28033)
- Developer figure: about 100 MB of RAM per 1 million files indexed. One user measured about 146.5 MB per million with no extra properties — [voidtools forum](https://voidtools.com/forum/viewtopic.php?p=28034); [voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=75831)
- The database lives at `%LOCALAPPDATA%\Everything\Everything.db` — [voidtools: Indexes](https://www.voidtools.com/support/everything/indexes)

**Obsidian Smart Connections**
- Local CPU embeddings by default. The maintainer points users to the default BGE-micro model, and one user fixed stuck indexing by switching to it. The cache lives in `<vault>/.smart-env` — [GitHub issue #597](https://www.github.com/brianpetro/obsidian-smart-connections/issues/597); [Obsidian forum](https://forum.obsidian.md/t/smart-connections-stopped-working/94928)

**AnythingLLM**
- Default embedder: all-MiniLM-L6-v2 on CPU, primarily English-trained, a 25 MB download on first embed. Wants at least 2 GB of free RAM. LanceDB is the default vector store, running in-process — [AnythingLLM docs: built-in embedder](https://docs.anythingllm.com/setup/embedder-configuration/local/built-in); [AnythingLLM docs: LanceDB](https://docs.anythingllm.com/setup/vector-database-configuration/local/lancedb)
- Changing the embedding model requires re-embedding every stored document — [AnythingLLM docs: embedder overview](https://docs.anythingllm.com/setup/embedder-configuration/overview)

**Khoj / Reor**
- Khoj: a bi-encoder embeds documents and queries, and vectors are regenerated on sync or model switch — [Khoj docs: Search](https://docs.khoj.dev/features/search). A third-party mirror of the docs names sentence-transformers/all-MiniLM-L6-v2 as the default — [mintlify mirror](https://www.mintlify.com/khoj-ai/khoj/features/search) (unofficial)
- Reor: Electron app on Ollama + Transformers.js + LanceDB, with embeddings and LLMs fully local — [Reor README](https://github.com/reorproject/reor)

**Code tools (Cursor / Sourcegraph / Zed / GitHub)**
- Cursor (blog, Jan 27 2026, "Securely indexing large codebases"): a client-side Merkle tree of file hashes finds the changed files. Changed files are split into syntactic chunks and embedded asynchronously, with embeddings cached by chunk content. A simhash of the tree lets a new teammate start from an existing team index. Translated versions of the post cite 3.2 MB of filename+SHA-256 data for a 50,000-file workspace, and median time-to-first-query falling from 7.87 s to 525 ms — [Cursor blog](https://cursor.com/blog/secure-codebase-indexing) [snippet; English page could not be fetched]
- GitHub code search ("Blackbird"): a custom Rust engine with n-gram ("sparse grams") inverted indexes. It is **not** embeddings — [GitHub blog, 2023-02-06](https://github.blog/engineering/architecture-optimization/the-technology-behind-githubs-new-code-search/)

### Inferences
- Every local embedding stack in this list reduces to: text extractor → chunker → small sentence model (about 22M parameters, 384-dimension class) → embedded ANN store. The differentiators are incremental update logic (Cursor's Merkle tree, content-hash caching) and *what* gets embedded, not the model.
- Microsoft and Apple can count on an NPU being present. A cross-platform third-party app cannot, so it must plan for CPU-only and treat any NPU or GPU as acceleration.

### Gaps
- Microsoft does not publish which model improved Windows Search uses, its embedding dimension, or how much of each document is embedded. No source found.
- Apple does not document which model backs Core Spotlight semantic search, or whether system Spotlight on macOS 26 embeds file *content* or only metadata.
- Whether AMD and Intel Copilot+ PCs received improved Windows Search by late 2026 is unconfirmed.
- Alfred internals and any Alfred AI search features were not found.
- Google Drive and Gmail semantic or Gemini search: no usable source surfaced in this pass.

## Q2. Index sizes, indexing time, steady-state resource use, query latency: published numbers

### Takeaway
Hard published numbers are rare. The best ones come from lexical systems (Everything about 100–150 MB per million files in RAM; GitHub Blackbird about 640 QPS per 64-core host) and from Cursor's sync metadata. OS-level semantic search has *no* published latency or index-size figures. The only independent measurement found (PCMag) shows initial semantic indexing on a Copilot+ PC took more than a night and was still incomplete.

### Cited Findings
**Measured / user-reported**
- PCMag: a Copilot+ PC had indexed only about half of the author's files after being left on and charging overnight — [PCMag via Yahoo](https://tech.yahoo.com/computing/articles/semantic-search-makes-copilot-pc-140000240.html)
- Everything: about 146.5 MB RAM per 1M files measured by a user, against about 100 MB per 1M from the developer — [voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=75831); [voidtools forum](https://voidtools.com/forum/viewtopic.php?p=28034)
- Smart Connections: a 7,810-file vault stalled at 5,140 files during initial embedding. The default CPU embedding "locks up my Obsidian instance for some time". One version slowed down from ingesting more than 1,000 embeddings one at a time — [GitHub #595/#597](https://www.github.com/brianpetro/obsidian-smart-connections/issues/595); [GitHub discussion #561](https://github.com/brianpetro/obsidian-smart-connections/discussions/561)
- Raycast vs Spotlight search time: 1.8 s vs 4.2 s average, one author's personal timing (anecdotal) — [DEV Community review](https://dev.to/pickuma/raycast-review-the-macos-launcher-that-developers-actually-keep-using-4ab0)

**Vendor-published**
- Windows Recall disk caps (Microsoft support): 256 GB device → 25 GB default (10 GB option); 512 GB → 75 GB default (50/25 options); 1 TB or more → 150 GB default (100/75/50/25 options). The oldest snapshots are deleted when the cap is hit — [Microsoft Support: Manage your Recall snapshots and disk space](https://support.microsoft.com/en-gb/windows/manage-your-recall-snapshots-and-disk-space-2c35b596-5a96-4090-b791-c27fae75f660); [Pureinfotech](https://pureinfotech.com/change-space-allocation-recall-windows-11/). LaptopMedia frames this as losing up to about 15% of storage — [LaptopMedia](https://laptopmedia.com/?p=1627588)
- Cursor: median time-to-first-query fell from 7.87 s to 525 ms by reusing a teammate's index, and a 50k-file workspace's hash manifest is 3.2 MB — [Cursor blog](https://cursor.com/blog/secure-codebase-indexing) [snippet from translated versions; unverified against English]
- GitHub Blackbird (Feb 2023): about 45M repos, 115 TB of code, 15.5B documents, deduplicated to about 28 TB unique. About 120,000 documents per second indexing, and about 640 queries per second on one 64-core host, compared with GitHub's estimate of 0.01 QPS for brute-force ripgrep at that scale — [GitHub blog](https://github.blog/engineering/architecture-optimization/the-technology-behind-githubs-new-code-search/); [The Register](https://www.theregister.com/2023/02/07/github_code_search/)
- Rewind (macOS) marketed "mind-boggling compression" of more than 10 GB of raw recording into under 3 MB (vendor claim, never independently verified here) — [9to5Mac](https://9to5mac.com/2025/12/05/rewind-limitless-meta-acquisition/)
- AnythingLLM: 25 MB model download and a recommended at least 2 GB of free RAM — [AnythingLLM docs](https://docs.anythingllm.com/setup/embedder-configuration/local/built-in)
- DeskSearch (Python, MIT) README claims 0.83 ms p50 query latency and ships a built-in benchmark command. This is self-reported — [PyPI: desksearch](https://pypi.org/project/desksearch/)

### Inferences
- The dominant cost of local semantic search is the *initial* embed of content: hours, and multi-night on a fresh Copilot+ PC. Query cost is not the bottleneck. A good UX needs incremental, resumable, power-aware indexing with visible progress, plus a lexical result that is instant while embeddings are missing.
- For scale: a 384-dimension float32 vector is 1.5 KB. At 1M chunks that is about 1.5 GB raw, about 10× Everything's whole RAM footprint per million files, before ANN graph overhead. Int8 or binary quantization (4–32× smaller) is effectively mandatory for an in-RAM index. (This is a derived calculation, not a cited figure.)

### Gaps
- No published query latency for Windows semantic search, Spotlight semantic search or Core Spotlight.
- No published CPU, RAM or battery figures for Windows semantic indexing beyond the "keep plugged in" guidance.
- Everything's NTFS initial index time: nothing citable found in this pass (common lore is "seconds for ~1M files" via MFT, but no source was retrieved).
- Recall's actual (not capped) storage growth per day of use: no measured figure retrieved.

## Q3. Documented shortfalls: complaints, accuracy, privacy and security, rollbacks, limits

### Takeaway
The pattern is clear. Shipped semantic search is gated (NPU, OS version, language), slow to index, and inconsistent in accuracy. The code-tool industry has largely **retreated from embeddings to lexical or agentic grep**: Sourcegraph in 2024, Zed in 2024, and Cursor in mid-2026. Screenshot-based "memory" products have privacy blow-ups and have been shut down (Rewind) or redesigned (Recall).

### Cited Findings
**Accuracy and coverage**
- PCMag: semantic search makes a Copilot+ PC smarter "but only sometimes". Searching didn't recognise Ableton Live as music software. A flamingo photo with no textual metadata wasn't found by the query "flamingo". Semantic search doesn't work in file-picker (Open/Save) dialogs — [PCMag via Yahoo](https://tech.yahoo.com/computing/articles/semantic-search-makes-copilot-pc-140000240.html); [Microsoft learning center / Register summary](https://www.theregister.com/2025/01/20/microsoft_unveils_windows_search_improvements/)
- A separate PCMag test: "update OS" failed to surface Windows Update while "update" alone worked — reported secondhand in [twit.tv](https://twit.tv/posts/tech/what-can-windows-11s-semantic-search-do-you) [secondary]
- Apple Developer Forums: "Core Spotlight Semantic Search – still non-functional for 1+ year after WWDC24?" Developers report identical results with semantic search on or off (macOS 26.2 beta era) — [Apple Developer Forums thread 793867](https://developer.apple.com/forums/thread/793867)
- Some Mac users explicitly don't want semantic search as the default for file lookup, and want deterministic name matching — [Michael Tsai blog](https://mjtsai.com/blog/2026/07/02/golden-gate-spotlight/)

**Resource complaints**
- macOS: a long-running Apple Community thread "Continued corespotlightd process CPU overload issues" (many pages, recurring on Tahoe 26.1). OSXDaily (May 2026) covers mds_stores excess memory and CPU, including a report starting after Tahoe 26.5. Triggers users cite: reindex after OS reinstall, new volumes, large open Pages documents. Workarounds: `mdutil` rebuild, deleting the CoreSpotlight folder — [Apple Community thread 255894068](https://discussions-jp-prz.apple.com/en/thread/255894068?page=20); [OSXDaily](https://osxdaily.com/2026/05/29/fix-mds_stores-on-mac-using-excess-memory-cpu/); [MacRumors forum](https://forums.macrumors.com/threads/severe-spotlight-reindexing-problems-root-cause.2480836/)
- Obsidian: users report the plugin re-indexing the entire vault on every startup, and "nearly endless indexing" — [Obsidian forum](https://forum.obsidian.md/t/reindexes-entire-vault-every-time-on-obsidian-startup/95724); [Obsidian forum](https://forum.obsidian.md/t/nearly-endless-indexing/82719)
- Everything: "Everything using a large amount of RAM" threads on file servers with very large indexes (for example 1.3 GB on 1.5) — [voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=60658); [voidtools forum](https://www.voidtools.com/forum/viewtopic.php?p=75831)

**Privacy and security**
- Recall v1 (May–June 2024) stored its snapshot database in a form researchers called mostly cleartext. Alexander Hagenah's "TotalRecall" PoC extracted it. Microsoft pulled Recall from the Copilot+ launch and re-architected it (VBS enclave, per-snapshot keys, opt-in) — [DEV Community summary](https://dev.to/vivian-voss/the-screenshot-diary-microsoft-recall-the-vault-and-the-wall-next-to-it-4j1p) [secondary]; [Microsoft 2024-09-27](https://blogs.windows.com/windowsexperience/2024/09/27/update-on-recall-security-and-privacy-architecture/); UK ICO concerns — [Windows Central](https://www.windowscentral.com/software-apps/windows-11/microsofts-new-windows-11-ai-recall-feature-is-causing-privacy-nightmares-for-the-uk-data-watchdog-even-before-it-ships); [Tom's Hardware](https://www.tomshardware.com/tech-industry/artificial-intelligence/total-recall-the-only-copilot-ai-feature-that-matters-is-a-huge-privacy-risk)
- Sourcegraph cited not sending code to a third-party embedding API as one reason to drop embeddings — [Sourcegraph Cody FAQ](https://5.6.sourcegraph.com/cody/faq)

**Rollbacks and removals**
- **Zed:** v0.128.3 (27 March, 2024 release line) "Breaking Changes: We are temporarily removing the semantic index in order to redesign it from scratch." — [Zed release v0.128.3](https://github.com/zed-industries/zed/releases/tag/v0.128.3). (Zed later relied on agentic tool use, i.e. grep and file reads, in its agent panel; the status of any rebuilt semantic index is in Gaps.)
- **Sourcegraph Cody:** removed remote embeddings for enterprise in January 2024 (PR #2879), replacing them with Sourcegraph Search for context. Reasons: scale across many and large repos, no third-party embedding API, and no embedding setup or refresh burden. Sourcegraph says search "works as well as embeddings and is sometimes better" (vendor claim). Later docs say embeddings are no longer produced or used — [GitHub PR sourcegraph/cody#2879](https://github.com/sourcegraph/cody/pull/2879); [Cody FAQ](https://5.6.sourcegraph.com/cody/faq); [Sourcegraph embeddings doc](https://sourcegraph.com/docs/cody/core-concepts/embeddings)
- **Cursor (2026):** removed the codebase-indexing settings page (status, included files, manual reindex). The search path reportedly no longer builds a semantic index or stores embeddings, replaced by a local "Instant Grep" index plus an Explore subagent. A Cursor staffer said models got good enough at grep and indexed search that the semantic path "was no longer helping in a meaningful way" (forum, Aug 2026). Sources disagree on timing (July vs August 2026, version 3.12) and say there was no changelog entry. This sits against Cursor's own Nov 2025 research claiming about 12.5% higher answer accuracy with semantic search plus grep than with grep alone — [Cursor forum thread](https://forum.cursor.com/t/what-do-you-think-about-cursor-removing-the-codebase-indexing-settings/165899); [Hacker News: "Cursor no longer indexes your codebase."](https://news.ycombinator.com/item?id=49487825); [vexp blog](https://vexp.dev/blog/cursor-codebase-indexing-stuck-fixes-local-alternatives) [snippet; forum not fetchable, so treat details as unverified]
- **Rewind / Limitless:** acquired by Meta, announced 2025-12-05. The Rewind Mac app was shut down, with all screen and audio capture disabled from 2025-12-19, and accounts in some regions (EU/UK) deleted after that date — [TechCrunch](https://www.techcrunch.com/2025/12/05/meta-acquires-ai-device-startup-limitless/); [9to5Mac](https://9to5mac.com/2025/12/05/rewind-limitless-meta-acquisition/)

**Limits**
- Windows improved search: Copilot+ only (40+ TOPS), Snapdragon first, local indexed locations only, not in Open/Save dialogs — sources above.
- AnythingLLM's default model is primarily English. Switching models breaks queries until re-embedding — [AnythingLLM docs](https://docs.anythingllm.com/setup/embedder-configuration/local/built-in)
- Raycast semantic extensions require Apple silicon and macOS 26+ — [Raycast store](https://www.raycast.com/nik_ustinovich/semantic-file-search)

### Inferences
- The code-tool retreat matters for Filex. When a strong lexical index exists and the consumer is an LLM agent that can iterate, embeddings add maintenance, privacy and staleness cost for marginal gain. For a *human* typing into a file explorer there is no agent loop, so the semantic layer has more to offer, mainly for vague-recall queries. It should still sit behind, not replace, the instant lexical path.
- NPU gating (Windows) and OS-version gating (Apple) mean a third-party cross-platform app can differentiate by offering semantic search on ordinary hardware. That needs CPU-only models small enough to avoid the Smart Connections UI-lockup and endless-index failures.
- Screenshot or "remember everything" capture is a privacy and regulatory minefield (Recall, Rewind). File-content embeddings of user-chosen folders are a much safer scope.

### Gaps
- Primary Cursor pages (blog and forum) could not be fetched. The exact removal date and version, and the 12.5% figure's methodology, are unverified.
- Whether Zed ever shipped a rebuilt semantic index after March 2024, or removed a later one, was not confirmed in this pass.
- Recall GA date and current opt-in status were not confirmed from a primary source this session.
- No independent accuracy benchmark (precision/recall) of Windows or Apple semantic file search exists in what was found.

## Q4. Lessons for a fast cross-platform file explorer adding semantic search later

### Takeaway
Keep the lexical index (Everything-class, about 100 MB per 1M names, instant) as the primary and always-correct path. Add semantic retrieval as an asynchronous, opt-in, folder-scoped, resumable layer with quantized vectors, and blend it in without ever gating keystroke latency on it.

### Cited Findings
- Lexical-first works at extreme scale: GitHub serves code search from n-gram indexes at about 640 QPS per host without embeddings — [GitHub blog](https://github.blog/engineering/architecture-optimization/the-technology-behind-githubs-new-code-search/)
- Incremental change detection via content hashing / Merkle trees and embedding caches keyed by chunk content is the proven update strategy — [Cursor blog](https://cursor.com/blog/secure-codebase-indexing) [snippet]
- Initial indexing on even NPU hardware can take more than a night. Microsoft asks users to stay plugged in — [PCMag via Yahoo](https://tech.yahoo.com/computing/articles/semantic-search-makes-copilot-pc-140000240.html)
- Model changes force full re-embeds — [AnythingLLM docs](https://docs.anythingllm.com/setup/embedder-configuration/overview); [Khoj docs](https://docs.khoj.dev/features/search)
- Users resent background indexers that pin the CPU (mds_stores, corespotlightd, Smart Connections) — sources in Q3.
- Raycast deliberately reuses the OS index rather than shipping its own, and inherits its failures ("only works when that index is healthy") — [Raycast manual](https://manual.raycast.com/file-search)

### Inferences
- Design implications: (1) version the embedding model in the index format and plan for re-embed migrations; (2) throttle indexing on battery and when the user is active, with visible progress and per-folder opt-in; (3) store int8 or binary-quantized vectors in a separate mmapped segment so the name index's memory budget is untouched; (4) show lexical results instantly and merge semantic hits asynchronously, never blocking the keystroke path; (5) never depend on an NPU, and use it opportunistically; (6) avoid screenshot capture entirely; (7) be honest about accuracy with a "semantic" badge or separate section, since Windows and Apple users complain when meaning-based results displace exact matches.
- Per the Filex CLAUDE.md Phase 3 gate, all of this is future work. These notes are research only.

### Gaps
- No public, apples-to-apples benchmark compares CPU-only small embedding models for file search latency or battery on laptops. That would need in-house measurement.

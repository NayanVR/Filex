# Corpus census: what real personal computers contain (sizing a local content-semantic index)

Scope: Phase 3 offline research only. Nothing here touches the Filex code tree. Two deliverables:
`census.py` (a read-only, aggregate-only census script in this folder) and published data on
personal file-system composition.

Research caveat: in this session, WebFetch could only reach `microsoft.com`. usenix.org, arxiv.org,
wisc.edu, snia.org, learn.microsoft.com and highscalability.com did not resolve. The Agrawal 2007
and Douceur 1999 PDFs were fetched from microsoft.com and their text was extracted locally with
`pdftotext`, so those numbers are **verified from full text**. Everything else is from search-result
snippets and is marked **[snippet]**.

## How many files, how many bytes, and how much is user documents vs system/apps?

### Takeaway
Corporate Windows desktop studies from 1998 to 2009 show file counts per PC growing from about 13K
(1998) to 90K (2004, mean) to 225K (2009, mean). Median file size stays around 4 KB, while mean
file size grows with media. The "Documents and Settings" subtree held a growing share of bytes, but
about 3/4 of files on a typical machine were never written locally: they were installed or copied.
Modern user-managed collections (Dinneen et al., 348 people) hold a median of about 29K and a mean
of about 193K files. Microsoft's Windows Search guidance treats about 30K indexed items as typical
and about 300K as a power user. So the realistic content-index target is tens of thousands of user
documents, not the millions of files on the disk.

### Cited Findings
**Douceur & Bolosky, SIGMETRICS 1999 ("A Large-Scale Study of File-System Contents"), full text verified**
- The dataset was 10,568 file systems on 4,801 Windows PCs at Microsoft, holding 140 million files and 10.5 TB. My arithmetic: about 13.2K files and about 1.0 GB per file system. — [Douceur & Bolosky 1999 PDF](https://www.microsoft.com/en-us/research/wp-content/uploads/1999/01/Sigmetrics1999.pdf)
- Mean file size ranged from 64 KB to 128 KB across file systems. Median file size ranged by a factor of 4, from 2 KB to 8 KB. — [same](https://www.microsoft.com/en-us/research/wp-content/uploads/1999/01/Sigmetrics1999.pdf)
- "On average, file systems are only half full." Extension popularity varies with the user's job function. Extension frequency fits Zipf/Lotka distributions. A short list of popular extensions accounts for 70% of all files, and `.dll` is over-represented. — [same](https://www.microsoft.com/en-us/research/wp-content/uploads/1999/01/Sigmetrics1999.pdf)

**Agrawal, Bolosky, Douceur & Lorch, FAST 2007 ("A Five-Year Study of File-System Metadata"), full text verified**
- The dataset covered 63,398 distinct Windows file systems at Microsoft, with annual snapshots from 2000 to 2004. 6,457 of them provided snapshots in multiple years. — [Agrawal et al. 2007 PDF](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- Files per file system: the mean grew from 30K to 90K and the median from 18K to 52K over 2000 to 2004. — [same, §3.1](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- Mean file size grew from 108 KB to 189 KB, a 75% increase. Most bytes in large files are video, database (pst/ost/mdf) and "blob" files (vhd, iso, bak, hiberfil). — [same, §3.2, Fig. 6](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- Used space per file system: the median grew from 2 GB to 13 GB and the mean from 3 GB to 18 GB. Capacity: the median grew from 5 GB to 40 GB. Median fullness fell from 47% to 42%. — [same, §5](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- The `Windows` subtree went from 2–3% to 11% of files and bytes. `Program Files` stayed at 12–16%. For `Documents and Settings`, the byte share "increased dramatically" while the file share stayed stable. The three subtrees together went from 25% to 40% of files and from 30% to 41% of bytes. — [same, §4.4 / Fig. 17](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- "Locally unwritten" files are those whose modification time predates their creation time, i.e. copied or installed files. Their share grew from a mean of 66% to 76% (median 70% to 78%). The authors read this as "users locally contribute to a decreasing fraction of their systems' content." — [same, §3.3](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- Median file age (time since create/modify) is 80 to 160 days, with no clear trend. — [same, §3.3](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)
- Eight extensions account for over 35% of files, and nine account for over 35% of bytes. `dll` holds the most bytes in every year, `vhd` is growing fast, and `gif`/`htm` are declining. — [same, §3.4](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)

**Meyer & Bolosky, FAST 2011 ("A Study of Practical Deduplication")**
- The dataset was 857 Microsoft desktops scanned over 4 weeks. Mean file system capacity was 194 GB. A file system held on average 225K files and 36K directories. Median file size was still about 4 KB, "consistent since 1981." [snippet] — [USENIX PDF](https://www.usenix.org/legacy/event/fast11/tech/full_papers/Meyer.pdf)

**Personal information management (user-managed collections, not whole disks)**
- Dinneen, Julien & Frissen (CHI 2019) studied 348 personal file collections. They hold about 29K files (median) and about 193K files (mean), are log-normally distributed, and have folder trees that are taller and wider than earlier estimates. The collections mix personal, work and study use. [snippet] — [CHI 2019 paper](http://library.usc.edu.ph/ACM/CHI2019/1proc/paper327.pdf); [catalog abstract](https://katalog.lib.cas.cz/KNAV/EdsRecord/edsair,edsair.doi...........2d1daf61288cab76f8e6b935f0008055)
- Dinneen & Nguyen (arXiv 2107.03272) used the same 348 participants and about 49M files. They found mean file size grew more than ten-fold since the mid-2000s, but most files are still under 8 MB. [snippet] — [arXiv 2107.03272](https://export.arxiv.org/pdf/2107.03272)
- Gonçalves & Jorge (2003): "average users have between 1,000 and 10,000 files," and "file-poor" users have fewer than 1,000. [snippet] — [Empirical study of personal document spaces](https://web.ist.utl.pt/~daniel.j.goncalves/publications/2003/empirical_study_of_pds_madeira.pdf)
- A student PIM study found a mean of 80.52 files (SD 170.17), which is a very different population. [snippet] — [JoDI article](https://jodi-ojs-tdl.tdl.org/jodi/article/download/438/541)

**Desktop-search index guidance**
- Microsoft's Windows Search guidance, as relayed by secondary sites: a typical user indexes fewer than 30,000 items and a power user about 300,000. Problems can start above 400,000 items, and the supported maximum is about 1M. The index is "generally less than 10%" of the indexed content size. One measured example was about 500 MB for about 100K items. [snippet, secondary] — [itechguides](https://www.itechguides.com/windows-11-search-indexing-find-its-status-and-understand-it/); [mundobytes](https://mundobytes.com/en/How-to-control-the-search-indexer-in-Windows-11/); [windowsforum](https://windowsforum.com/news/windows-11-search-check-windows-db-size-on-disk.444857/)
- Reports of Windows.db growing past 100 GB in pathological cases. [snippet, news] — [pbxscience](https://pbxscience.com/windows-11-search-indexing-can-balloon-past-100gb/)

**Backup-vendor telemetry (a proxy for "user data")**
- Backblaze, January 2020: the average restore was 29,927 files / 42.16 GB for a ZIP restore, 518,756 files / 2,081 GB for a USB HDD restore, and 232,712 files / 131.95 GB for a USB flash restore. These are restores, which skew toward full-machine recoveries, not per-user backup size. [snippet] — [Backblaze, "50 Billion Restores and Counting"](https://www.backblaze.com/blog/50-billion-restores-and-counting/)

### Inferences
- A whole disk has about 100K to 1M+ files (Meyer 2011 mean is 225K; my dev container has 430K files on `/`). The "personal" subset worth content-indexing is about 1 to 2 orders of magnitude smaller. Agrawal's data puts about 3/4 of files as not locally written, and Windows Search sizes a typical user at 30K items. Planning range for a content index: about 10K–50K documents for typical users, about 300K for heavy users, and a hard design ceiling of about 1M.
- Median file size has stayed at about 4 KB for 30 years, while the mean is dominated by media and blobs. Text volume therefore scales with document count, not with disk bytes. Byte totals are a poor proxy, so the index must be budgeted per document and per chunk.
- Provenance filtering (skip `Windows`, `Program Files`, `node_modules`, caches, VCS) is the single biggest lever. On my dev-container smoke test, dev packages, build output and system files are >95% of files.

### Gaps
- No full text was fetched for Meyer 2011 (usenix.org was unreachable), so the per-file-type breakdown and the "72%" figure are unverified.
- No vendor telemetry was found on document counts per consumer user: none from Apple/Spotlight, Microsoft OneDrive, Dropbox or Google Drive. No published Spotlight index size per user was found.
- All large-N studies are of corporate Microsoft desktops from 1998 to 2009, before modern cloud sync and before photo libraries dominated. Modern consumer machines (macOS, OneDrive/iCloud placeholders) are unstudied in the sources I could reach. This is exactly why `census.py` exists.
- Learn.microsoft.com was unreachable, so the 30K/300K/1M Windows Search figures are from secondary sites.

## How much duplication is there, and how big are documents / how much text do they hold?

### Takeaway
Whole-file deduplication captures about 3/4 of what aggressive block-level dedup captures on live
desktops. Dinneen & Julien reportedly found that a quarter or more of personal collections are
duplicates. For a content index, that means exact-hash dedup before embedding is cheap and likely
cuts work by about 10–25%. No published source gives "extractable text per document" for personal
corpora, so `census.py` measures it directly.

### Cited Findings
- On live file systems, whole-file dedup achieves about three-quarters of the savings of the most aggressive block-level dedup. On backup images it achieves 87%. Pooling all 857 machines into one dedup domain matters more than the chunking algorithm. The slides put the benefit of fine-grained dedup under 20%. [snippet] — [Meyer & Bolosky FAST'11 abstract (Semantic Scholar)](https://www.semanticscholar.org/paper/A-study-of-practical-deduplication-Meyer-Bolosky/02cc5b5ad2d7ca9f83c9e566bcb5f9b608ab0619); [StorageMojo summary](https://storagemojo.com/2011/05/03/all-de-dup-works/); [FAST'11 slides](https://www.usenix.org/legacy/event/fast11/tech/slides/meyer.pdf)
- Dinneen & Julien (ASIS&T 2019), "What's in People's Digital File Collections?", studied the contents and duplication of the same 348 collections. They found that all collections contain many images and that some intuitively common file types are "surprisingly scarce." The "a quarter or more of personal file collections are duplications" figure comes from a **secondary citation** of this paper, not the paper itself. [snippet] — [Wiley](https://asistdl.onlinelibrary.wiley.com/doi/10.1002/pra2.64); [arXiv 2402.06421](https://arxiv.org/abs/2402.06421)
- Agrawal 2007: copied/installed ("locally unwritten") files grew to 76% (mean). The authors explicitly conclude that "identifying and coalescing identical copies [will] become increasingly important." — [Agrawal et al. 2007 PDF](https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/fast07-final.pdf)

### Inferences
- Exact-hash dedup is nearly free with a size-collision prefilter (only files sharing an exact byte size get hashed). `census.py` does this. On `/` of the dev container, 7,838 of 10,358 text-ish docs shared a size, hashing them took 44 MB of reads, and the run found 27% redundant copies (vendored READMEs and licenses).
- Version families (`_v2`, `final`, `(1)`, `copy`) are a near-duplicate signal for personal folders specifically. In package trees they are noise, which is why the census counts a family only when at least one member carries a version marker.

### Gaps
- No published per-type text yield (chars/page, chars/docx) for personal corpora was found. The smoke-test yields below come from a dev container's vendored test fixtures and are **not representative**.
- No published near-duplicate (version-family) rate for personal folders was found.

## census.py: design, how to run, and smoke-test results (NOT representative data)

### Takeaway
`census.py` is 414 lines of Python 3 stdlib code. It is read-only and prints aggregates only. It ran
in 0.3–0.6 s on a 6.5 GB home directory and in 4.9–6.6 s warm (68.5 s cold) on a 42 GB root
filesystem with 430K files and 71K directories, with a 66 MB peak RSS. Its crude PDF text estimator
was within about 8% of `pdftotext` (non-whitespace chars) on 60 PDFs. Page counts matched `pdfinfo`
on 56 of 60 PDFs; the 4 mismatches were malformed test fixtures.

### How to run
```
python3 census.py                      # your home directory, "personal" text scope, 300 s budget
python3 census.py ~ --text-scope all   # also count docs/code inside app/package/cache dirs
python3 census.py ~ --sample 500 --max-seconds 900 --json > census.json
python3 census.py / --xdev             # whole volume, no mount crossing
```
Windows: `py census.py %USERPROFILE%`. macOS: grant Terminal Full Disk Access, or TCC will hide parts of `~/Library` and `~/Documents`.

Flags:
- `--sample N`: number of files per extension reservoir-sampled for text extraction. Default 200.
- `--max-seconds`: total time budget. The walk gets 60%, text extraction runs until 85%, and hashing until 97%. When the budget runs out, the output is marked `truncated=True`.
- `--max-hash-mb`: cap on bytes hashed for duplicate detection. Default 4096.
- `--text-scope`: `personal` (default) covers `user_folder` plus unclassified home files. `all` covers everything.
- `--xdev`: do not cross filesystem boundaries.
- `--json`: machine-readable output.
- `--seed`: sampling seed.

### What it reads and prints
- Cloud online-only placeholders are counted but never opened, so the census never triggers a download. On Windows these are files with the OFFLINE, RECALL_ON_OPEN or RECALL_ON_DATA_ACCESS attribute; on macOS, files with SF_DATALESS. This check is untested here because Linux has neither.
- It reads only `lstat` metadata for every entry. It opens file contents only for the sampled text-extraction files and for same-size document candidates during hashing, always with `open(..., "rb")` or `zipfile` in read mode. It never follows symlinks, skips `/proc /sys /dev /run`, writes nothing and makes no network calls.
- Output contains only extension labels and fixed class names. I grepped every smoke-test output for `/root`, `/home`, `/usr`, `.claude` and `Filex`; the only hit was the literal title "Filex corpus census".
- Provenance classes: `vcs`, `dev_package`, `build_output`, `cache`, `app_data`, `system`, `user_folder`, `hidden_other`, `home_other`, `other`. The first rule that matches any lower-cased path component wins. A hidden dot-directory under home overrides `user_folder` (so `~/.tool/projects` counts as app state). System names like `lib`/`bin` are ignored under home.
- Approximations (also listed in the script header):
  - txt/md/code: UTF-8 decoded length of the first 8 MiB.
  - docx/xlsx/pptx/odt/ods/odp: lengths of the XML text nodes.
  - pdf: string operands inside `BT…ET` text objects of Flate or unfiltered streams, with hex strings counted as len/2. Page count is the number of `/Type /Page` occurrences, including inside compressed object streams.
  - rtf: regex strip of control words. Font-table names leak in.
  - doc/xls/ppt: not extracted.
  - Totals use a ratio estimator (chars/byte × bytes) and a per-file-mean estimator. Tokens are about chars/4, and chunks are 512 tokens.
  - A version family is ≥2 same-normalised-stem documents where at least one name carries a marker (`v2`, `final`, `copy`, `(1)`, dates, …).

### Validation (scratch fixtures under the census scratchpad)
- Synthetic fixture: the docx (18 chars), pptx (12), xlsx (11) and hand-built PDF (17 chars, 2 pages) all matched the expected counts exactly. An exact duplicate placed in `Downloads/` was found (1 group). `report_v2`, `paper (1)` and `notes final` were flagged as version markers, forming 2 families. `Documents/node_modules/...` was classified as `dev_package`.
- PDF estimator compared with poppler on all 60 PDFs on `/`:
  - Crude total: 485,004 chars.
  - `pdftotext` non-whitespace total: 450,503 chars (crude is +7.7%).
  - `pdftotext` total including whitespace: 570,426 chars.
  - Before I restricted matching to `BT…ET` and tolerated trailing EOL bytes after zlib data, one 15-page paper under-counted by 15×. Watch for this in any future crude extractor.

### Smoke test 1: `/root` (home of this dev container), default `--text-scope personal`
Wall time was 0.3–0.4 s (warm) and peak RSS 19 MB, over 14,312 directories with 0 errors. **There are no personal documents**: this is a dev container, so the personal scope is empty (one stray JSON file).
```
provenance          documents          code              images          other
app_data            12 / 483B          35 / 54.4K        0               78 / 86.5M
cache               0                  2 / 16.6K         0               825 / 3.1G
dev_package         1543 / 10.4M       31158 / 614.9M    295 / 12.5M     12242 / 2.4G
hidden_other        121 / 1.3M         299 / 4.6M        0               180 / 120.0M
home_other          0                  1 / 182.3K        0               4 / 3.7K
```
With `--text-scope all` (0.6 s, 59 MB RSS), the run found 1,676 md/txt/pdf documents (almost all in `~/.cargo`/`~/.rustup`). Exact duplicates: 92 groups and 123 redundant copies (7.3%). Text is dominated by `.rs` (550M chars, the Rust toolchain sources).

### Smoke test 2: `/ --xdev --text-scope all` (root filesystem of the dev container, 42 GB used)
Wall time was 68.5 s on a cold cache and 4.9–6.6 s warm, with a 66 MB peak RSS, 71,376 directories and 0 errors. On 4 vCPU / 16 GB, a `--max-seconds 1` run truncated correctly (`truncated=True`, 21,585 dirs walked).
```
provenance      documents        code               images           archives          other
build_output    3 / 33.5K        2281 / 6.5M        0                0                 19469 / 9.6G
cache           766 / 21.8M      1443 / 96.9M       76 / 3.7M        8 / 182.5M        2334 / 6.5G
dev_package     8260 / 41.0M     205308 / 3.1G      17429 / 24.5M    435 / 21.4M       64111 / 14.4G
other           142 / 2.6M       12368 / 253.3M     181 / 5.6M       986 / 15.5M       4866 / 227.1M
system          1054 / 38.9M     71327 / 795.8M     6414 / 24.0M     2029 / 193.8M     38035 / 5.2G
vcs             0                0                  0                0                 256 / 87.5M
(app_data, hidden_other, home_other: < 600 files total)

Documents by ext (+ size histogram <4K 4-16K 16-64K 64-256K 256K-1M 1-4M 4-16M 16-64M >=64M)
  md    5678 files  36.8M  [3758 1370 499 44 7 0 0 0 0]
  txt   4577 files  50.3M  [3955 332 184 71 26 9 0 0 0]
  pdf     60 files  14.8M  [17 13 12 10 4 3 1 0 0]
  docx    31 files   3.7M  [1 0 15 11 3 1 0 0 0]
  odt 4, rtf 3, pptx 3, xlsx 1, ods 1
Document mtime age: <7d 4320 | 7-30d 32 | 30-90d 12 | 90d-1y 177 | 1-3y 93 | 3-5y 20 | >=5y 5704
Text yield (sampled):
  txt  n=200 med 702 chars   c/B 0.995
  md   n=200 med 2683 chars  c/B 0.997
  docx n=31  med 38746 chars c/B 0.304  (zero-text 7%)
  pdf  n=60  med 40 chars    c/B 0.031  (zero-text 32%; median 1 page, mean 6.3 pages)
  TOTAL (docs+code) ~4.57G chars ~ 1.14G tokens ~ 2.23M 512-token chunks  <- dominated by vendored code/json
Duplicates among 10,358 docs: 7,838 hashed (43.9 MB), 1,964 exact-dup groups,
  2,800 redundant copies (27.0%), 1,067 version-marked names, 260 version families (3,375 files)
```
Full raw outputs are in `/tmp/claude-0/s/345747036881/scratchpad/content-bench/census/{home_personal,home_all,root_all,root_budget20,fixture}.txt` (scratch, may be cleared).

### Inferences
- The census walk is cheap: about 87K dirs/s warm in pure Python on the root FS. The cold-cache walk (68.5 s) is dominated by metadata I/O. A Rust content indexer should therefore piggyback on Filex's existing daemon index, which already holds sizes, mtimes and paths, rather than re-walk.
- On a developer machine, provenance filtering is make-or-break. Indexing "all text-like files" here would be about 1.1G tokens (2.2M chunks), almost all third-party code. Restricting to user folders reduces it to near zero.
- The mtime histogram is unreliable inside package trees: archives restore epoch or old mtimes, giving 5,704 docs ≥5 years old. Recency should be measured only on `user_folder` and `home_other`.
- The PDF median of 40 chars and 32% zero-text are artefacts of test-fixture PDFs, but they show that the estimator surfaces "needs OCR" files instead of silently dropping them.

### Gaps
- No real personal machine was measured. Representative numbers need volunteers running `census.py` on macOS, Windows and Linux homes; I suggest collecting the `--json` output.
- Not extracted: legacy `.doc/.xls/.ppt`, iWork packages (`.pages/.key/.numbers`), `.epub`, email stores (`.pst/.mbox`). The cloud-placeholder skip (OneDrive/iCloud) is implemented but has not been exercised on a real Windows or macOS machine.
- PDF extraction ignores ToUnicode/CID mapping, so it counts glyphs, not Unicode characters. It is good for volume, useless for content.

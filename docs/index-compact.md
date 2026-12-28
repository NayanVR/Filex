# Compact index format and search

The compact index changes the representation rather than dropping search
features. It preserves NFC/full case folding, original-name boundary unions,
exact/prefix/boundary/substring rank, bounded fuzzy candidates, native names,
64-bit identities, metadata filters and the WAL. Formats 5–6 (December 2026, below)
keeps one recovery generation; corruption falls back to a reconcile walk.

## Search unique names, not every character position

The earlier FM representation (removed in 2026-10) stored a suffix-to-name wavelet matrix, a BWT
matrix, and additional boundary-ranking structures. Together those structures
occupied about 90 MiB in the saved 2.13-million-entry corpus. They bought much lower
literal-query latency than this application requires.

New indexes retain the ranked unique-name dictionary, name-to-file postings,
lexical prefix lookup, and the small prefix-ranking matrix. They replace the
large substring and boundary structures with transposed gram signatures:

- Each group contains 64 consecutive names in static rank order.
- A 4,096-bucket signature records all one-, two-, and three-byte grams in a
  group. Each gram sets two hash positions. The transposed layout makes a query
  an intersection of small contiguous bit vectors.
- A separate 1,024-bucket signature records grams at original word boundaries.
  Boundary retrieval intersects this signature with the full-query signature;
  testing just the first gram was too permissive for rare long queries.
- Candidates are visited in name-rank order and checked against actual name
  bytes. Collisions can increase work but cannot create returned false matches.
- Boundary candidates are exhausted, or fill the requested page, before
  substring candidates are considered. The original boundary bit vector is
  retained because case folding can erase CamelCase boundaries.
- One- and two-byte queries use their corresponding signatures. Unicode queries
  use normalized UTF-8 bytes and are verified against the complete string.
  This is not a three-character-minimum search interface.

The two accelerators occupy about 6.7 MiB on this corpus. The query planner uses
admitted groups as a conservative name-count estimate; it does not treat that
estimate as an exact hit count. Literal recall and static rank are unchanged.
Signature geometry, hash version and required gram bits are validated on load.

## Block-packed catalog columns

Numeric columns use independently decodable blocks of 256 entries. A block
stores its minimum value and the number of bits needed for each delta. Constant
blocks have no value payload. Signed timestamps use an order-preserving unsigned
mapping, retaining the entire i64 domain. File IDs and native identities retain
the entire u64 domain, including large IDs and gaps after deletion.

Reads decode one value from the mapped block; loading does not expand columns
into full-width arrays. All widths, offsets, lengths, additions and integer
ranges are validated before query access. Catalog lookup ordering, permutations,
parent relationships and tree validation remain in place.

Compression happens before name-search construction so the builder does not
retain all full-width columns alongside its normalization dictionaries. The
builder no longer creates the large suffix array or substring/BWT matrices.

## Size-first text and postings (format 4)

Raw native filenames and normalized search text use independent 64 KiB DEFLATE
pages on disk. Logical byte offsets remain stable, including names that cross
page boundaries. Text is stored plain if compression would increase its size.
The portable disk codec uses flate2's pure Rust backend
([backend documentation](https://docs.rs/flate2/1.1.9/flate2/)).

Query access uses a different representation. The normalized search dictionary
is decoded once at load (22.05 MiB for the saved corpus). Broad candidate scans
read its bytes directly; paying decompression costs repeatedly made them too
slow. Native names stay compressed: validation converts their pages once into
in-memory LZ4 blocks, decoded through a 16-page LRU (about 1 MiB). Encoded blocks
occupy one anonymous mapping, avoiding allocator retention
from growing and shrinking large buffers. It reserves virtual address space for
the worst case but touches only the encoded payload. The block codec uses safe
encoding and checked, safe decoding
([LZ4 API](https://docs.rs/lz4_flex/0.14.0/lz4_flex/block/index.html)).
Neither runtime representation is serialized, so existing format-4 files gain
the speedup simply by loading them in the updated daemon, without a rebuild.

A query cursor reads candidate names without copying each string or taking the
page-cache lock for each candidate. Crossing page boundaries remains supported.
Unfiltered catalog queries avoid unnecessary name decoding for empty predicates;
native path and record construction reuse the already-owned decoded bytes.

The reader validates page offsets, exact decoded lengths, stream completion, and
input consumption before exposing a segment. Decompression output is limited to
one page plus a byte to detect oversized data. At startup, child-order validation
decodes the raw pool once into temporary memory; repeatedly decoding randomly
ordered child names made validation unnecessarily slow. That temporary uses an
anonymous mapping, released on drop before fresh file mappings are installed,
so the allocator cannot retain the whole buffer afterward. Allocator cache
relief also releases other unused startup buffers on macOS and glibc Linux.
The native-name pool is never expanded in full during normal queries. The
normalized search dictionary deliberately remains decoded for fast scanning.

Name and posting offsets use the same block-packed columns as catalog metadata.
Coarse metadata postings also encode consecutive ordinals as runs. Their exact
cardinalities are stored separately so the query planner cannot confuse a tiny
compressed run with a tiny result set. Sparse name/fuzzy postings retain delta
varints. Every run, addition, count, and list boundary is checked on load.

The size-first policy has no 10 ms search gate. Measurements below describe the
latency cost; correctness, ranking, native bytes and recovery remain mandatory.

## Formats 5–6: derive, don't store (December 2026)

Format 5 (`FXSEG005`) asks of every persisted structure whether loading could
rebuild it more cheaply than storing it costs. Most query accelerators fail
that test. The bounded fuzzy dictionary is the exception: rebuilding it takes
seconds.

**Derived at load, never written:**

- Gram and boundary signatures. Format 4 recomputed these at load just to
  validate the stored copy.
- The wavelet prefix matrix and the RankBits boundary vectors.
- Name-to-file postings, inverted from the per-entry `names` column.
- Dictionary offsets and the rank permutation. The normalized dictionary is
  stored once, lexicographically and front-coded, as a single DEFLATE stream.
  Load recovers rank order (length, then bytes) with a stable counting sort by
  length.

**Native names are not stored twice.** Each entry stores its normalized name
id plus a per-name spelling number (`variants`). Spelling 0 means the native
bytes equal the normalized text, which covers most names on a typical disk.
Other spellings live in a small table (`segment/spellings.rs`):

- An ASCII case mask lists uppercase positions as varint deltas.
- Otherwise the spelling is stored verbatim. Unicode, NFD and Windows `~` cases
  are rare.
- Non-UTF-8 names, roots and names that fold to nothing use opaque ids above the
  dictionary.

The boundary union is recomputed from the spellings in use, so CamelCase
boundaries erased by folding still rank. Load validates every reference, case
mask and verbatim spelling against the dictionary.

**Columns:**

- Block offsets are recomputed from widths, not stored.
- A column whose values track their index stores `value + bias - index`
  when that packs smaller (format 6). File IDs then carry no payload, and the
  child order of a canonical walk, a near-identity permutation, costs almost
  nothing.
- Metadata is a few kilobytes of JSON, down from about 1 MB of key lists and
  block tables.
- Births are milliseconds, not nanoseconds: Unix `as_millis`, Windows
  `FILETIME / 10_000` (`Identity::birth_from_filetime`). The identity tuple
  still includes the inode or file id, so ms precision only matters for an
  inode reused within the same millisecond.

**Canonical walk order.** The ingest walk allocates IDs breadth-first, with
siblings in native byte order (`ingest/walk.rs`, `LIST_AHEAD` = 256
directories). A fresh catalog's child order and parent column are therefore
nearly the identity permutation: children drop from about 11.6 to 0.4 bits
per entry.

**Disk lifecycle:**

- The writer retains one generation (`RETAINED_GENERATIONS`), not two. A
  corrupt manifest or segment is recovered by a reconcile walk, which takes a
  few seconds on a large disk.
- Builder spool records are varint-coded: about 28 bytes plus the name, down
  from 66 bytes plus the name.
- The worker deletes the spool before writing the new segment, so the spool and
  the new base are never on disk at the same time.
- The old manifest's segments are deleted as soon as no query maps them.

### Results

Both corpora were measured on Linux in a container. They are not the macOS
corpus behind the format-4 tables below.

The real corpus is a walk of `/` from the development container: 480,085
entries, real inodes and ms births. The large corpus replicates that walk 4×
under one root, with a third of the replicated names altered, for 1,920,340
entries. Both formats were built from the same records.

The `dump` output (every record, `child`, `find_native`, child ids, every name
and its postings, 37 fixture queries at four limits, substring recall and fuzzy
candidates) is byte-identical between the two formats on both corpora.

| Measurement, 1.92M entries | Format 4 | Format 5 |
|---|---:|---:|
| One base segment | 56.07 MB (29.2 B/entry) | 31.97 MB (16.6 B/entry) |
| Steady-state disk (retained generations) | 112.1 MB (2 bases) | 32.0 MB (1 base) |
| Mixed fixtures p95, 740 queries | 3.24–3.29 ms | 1.12–1.13 ms |
| Typing prefixes p95, 3,320 queries | 3.57–3.77 ms | 1.02–1.09 ms |
| Warm query RSS | 57.6–58.9 MB | 47.3–48.8 MB |
| Validated load, warm cache | 2.05–2.35 s | 1.72–1.82 s |
| Single-threaded build (lab) | 4.8 s | 5.4 s |

| Measurement, 480k real entries | Format 4 | Format 5 |
|---|---:|---:|
| One base segment | 19.02 MB (39.6 B/entry) | 9.89 MB (20.6 B/entry) |
| Same, old ingest (ns births, unsorted walk) | 20.24 MB (43.4 B/entry) | — |
| Build spool | 38.9 MB | 20.7 MB |
| Mixed fixtures p95 | 1.97 ms | 0.74 ms |
| Warm query RSS | 28.3 MB | 21.2 MB |

Peak disk during a base rebuild:

- Format 4 held two bases, the spool and the new base: about 4 × base + 2 ×
  names.
- Format 5 holds one base plus the spool, then one base plus the new base.

On the 1.92M corpus that is roughly 323 MB before and roughly 115 MB after.

The largest remaining parts of the real-corpus segment:

- Bounded fuzzy dictionary: 1.75 MiB. It is capped at 100k keys, so it does
  not grow with the disk.
- Normalized names column: 1.0 MiB.
- Identity order: 0.94 MiB.
- Dictionary: 0.89 MiB.
- Sizes: 0.88 MiB.
- Native keys: 0.85 MiB.

Search queries are faster because candidate scans read plain normalized bytes,
and native names come from the decoded dictionary. Format 4 instead decoded
LZ4 pages through an LRU, so `lz4_flex` and the page caches have been removed.

### Format 6: relative columns and a faster load

Format 6 (`FXSEG006`) changes one thing on disk: a column may be packed
relative to its index with a bias (`columns.rs`, chosen when smaller). The
rest of format 6 is how loading works:

- **ID lookups search only the gaps.** `slot(id)` uses
  `Column::position_strict`. A strictly increasing column can only hold `id`
  within the range its gaps allow, so a gap-free catalog resolves an ID in
  O(1). This also speeds up path rebuilding during queries.
- **Validation overlaps search derivation.** These checks read only columns,
  so they run on their own threads while the search index is derived:
  - the parent tree (roots, directories, cycles, one parent lookup per record);
  - the identity order;
  - the child order.

  The substring signatures and the prefix wavelet need only the dictionary,
  so they build while the postings and boundaries are derived.
- **Child order compares integers.** Siblings that are both spelled as their
  folded text compare by dictionary byte position, not by bytes. The check
  may run before references are validated, so it resolves spellings with
  `Spellings::try_spelling`, which fails instead of panicking.
- **Column load checks blocks, not values.** It checks each block's bounds
  and decodes values only when the bounds cannot prove they fit.
- **One redundant check is gone.** Search postings are no longer
  bounds-checked, because load derives them from the names column.

| Measurement | Format 5 | Format 6 |
|---|---:|---:|
| One base segment, 1.92M entries | 31.97 MB | 29.71 MB (15.5 B/entry) |
| One base segment, 480k real entries | 9.89 MB | 9.25 MB (19.3 B/entry) |
| Validated load, 1.92M entries | 1.72–1.82 s | 0.67–0.85 s |
| Mixed fixtures p50 / p95, 1.92M | 0.40 / 1.12 ms | 0.29 / 1.04–1.06 ms |
| Typing prefixes p50 / p95, 1.92M | 0.37–0.39 / 1.02–1.09 ms | 0.24 / 0.86–0.87 ms |
| Warm query RSS, 1.92M | 47.3–48.8 MB | 48.9–50.5 MB |

The load figures come from a 4-core container, where the parallel phases
compete with each other. RSS is about 1.6 MB higher than format 5 because
structures are now allocated on several threads, into separate allocator
arenas.

These were measured and rejected:

- **Deriving the fuzzy dictionary at load.** It takes 0.75 s single-threaded
  for 466k names, about as long as the whole load.
- **Deriving metadata postings at load.** They would move about 0.7 MiB per
  480k entries from mapped, evictable pages onto the heap.
- **A tighter posting codec.** It would save at most about 0.4 MiB.

With semantic search (Phase 3) in mind, the name index is now a small part
of the budget: about 30 MB on disk and about 50 MB of query RSS for 1.9M
files. The catalog's stable file IDs are what a future embedding store would
key on. That store should be a separate sidecar, so the filename index never
pays for it.


## Construction and recovery

The isolated builder process remains: exiting it releases allocator caches.
Its version-4 scratch spool has a JSON header followed by binary records. Each
record has varint-coded metadata (about 28 bytes) and the original name bytes. Optional size and
mtime presence is explicit. Names and records remain length-bounded; truncated
records fail the whole build. The worker rejects any other request version.
This scratch codec does not change WAL serialization.

The worker tracks spool offsets while reading and preserves buffered reads for
adjacent records. It seeks only when ID sorting changes the input order. For an
unchanged validated base (including overlays that only append new IDs), record
enumeration reads known catalog slots directly instead of reconstructing every
path. Changes to existing IDs or roots retain the ancestor-validation path.

Segment files start with `FXSEG006`, the only layout readers accept; an index
written in an earlier layout is rebuilt by a reconcile. Generation filenames
retain the `.fx2` suffix; the header identifies the segment layout.
Downgrading requires rebuilding with the older application.

## Validation and reproduction

The laboratory's `verify OLD NEW` mode compares every record, every ranked name,
and every name-to-file and metadata posting. It checks all 37 fixture queries against the
exhaustive old-index oracle at limits 1, 100, 202 and 1,000, compares complete
substring recall, and compares fuzzy candidates. Reports contain aggregate
counts only. `mapped` measures the query engine with catalog reads and result
paths, excluding IPC and UI debounce. `profile` additionally separates planning,
name retrieval and fuzzy costs. `mixed` rotates the 37 fixtures across 20 rounds;
`typing` does the same for their 166 Unicode-safe prefixes. These modes avoid
repeating a single query to warm it before measuring the next query.

```sh
cargo build --locked --release --no-default-features --features index-v2-lab \
  --bin filex-index-lab --bin filex-indexd
target/release/filex-index-lab compact OLD_SEGMENT NEW_SEGMENT
target/release/filex-index-lab verify OLD_SEGMENT NEW_SEGMENT
target/release/filex-index-lab mapped NEW_SEGMENT
target/release/filex-index-lab mixed NEW_SEGMENT
target/release/filex-index-lab typing NEW_SEGMENT
```

Tests cover small and large limits, complete recall, overlapping matches,
normalization and boundary unions, signature collisions, mapped round trips,
bit widths 1–64, constant/empty columns, signed extrema, malformed columns,
missing signatures, old-format migration, binary-spool truncations, worker
lifetime, corruption recovery and existing daemon/IPC behavior.

Private corpus files and raw measurement output stay under ignored `target/`.
The archived corpus has zero native-identity columns inherited from its export;
its compression ratio must not be generalized to every live filesystem. The
benchmarks use warm filesystem caches and do not represent cold-device latency
or the full UI/watchers workload.

## macOS live-volume runs, December 28, 2026 (FIL-7)

`scripts/qualify_macos.py` on a real home folder: Apple Silicon, 8 cores,
16 GB, macOS 26.6, 92% full disk, everyday apps open, 107 days since boot.
Release daemon on the real roots with a private HOME, so the installed Filex
and its index stayed out of it (it was watching the same folders). One run
each. Memory is phys_footprint, as Activity Monitor shows it.

| Measurement | Result |
|---|---:|
| Files indexed / unreadable | 669,949 / 3 |
| Empty index to searchable | 11.9 s |
| Index on disk | 14.4 MiB |
| Peak while indexing: daemon / worker / both | 55 / 167 / 197 MiB |
| Idle, 60 s: footprint / CPU | 57 MiB / 0.26% |
| SIGTERM to exit | 0.13 s |
| Restart, index not cached: first answer | 0.34 s |
| 37 queries, index evicted before each: p50 / p95 / max | 12.0 / 39.2 / 41.3 ms |
| Same queries, warm: p50 / p95 / max | 1.1 / 2.5 / 2.7 ms |
| Churn, 3 min: query p50 / p95 / max | 4.7 / 8.8 / 11.8 ms |
| Churn: daemon peak / with worker / CPU | 57 / 59 MiB / 22.5% |

"Evicted" is `msync(MS_INVALIDATE)` on the index files, checked with
`mincore` (0% resident). The kernel's directory cache stayed warm, so the
11.9 s is **not** an after-reboot number. For that, run
`python3 scripts/qualify_macos.py startup` straight after a restart.

**Churn's CPU is whole-home walks (FIL-88).** Creating or deleting a 5,000-file
folder made FSEvents report dropped events at or above the root, and
that walks every root: about 9 s, at most once a minute, for as long as the
churn lasts. The installed 0.6.2 daemon did the same beside it. The walks that
found few changes published a delta.

### Where a build's memory goes

Live heap by phase, rebuilding the 669,951-entry base above (temporary
instrumentation, 0.5 ms sampling; the process peaked at 180 MiB footprint):

| Phase | Peak live heap |
|---|---:|
| Read every record: raw columns, names, name hash table | **99.6 MiB** |
| Filters and sort orders | 96.9 MiB |
| Fold names | 86.3 MiB |
| Typo index | 86.7 MiB |
| Everything later | ≤ 76 MiB |

The bottleneck is holding every file's record uncompressed at once: 68 bytes
of columns per file (~43 MiB here) plus the names and a 28 MiB hash table
that removes duplicates. It grows with the file count whatever the later
phases do, so 10M files needs a build that never holds them all (FIL-84).

### App memory while browsing

A release build opened six folders, three photo folders and a 20,000-file
folder, then the daemon answered 300 searches. Driven from the command line, so no
scrolling or typing in the window.

| | Before | After |
|---|---:|---:|
| App, indexed and idle | 81 MiB | 80 MiB |
| App, peak in photo folders | 345 MiB | 338 MiB |
| App, after everything | **367 MiB** | **107 MiB** |
| Daemon, throughout | ≤ 55 MiB | ≤ 40 MiB |

Only about 30 MiB of the 367 was live. The rest was freed photo decode buffers
the allocator kept; the app now returns them once thumbnails settle
(`purge_after_thumbnails`).

## Linux qualification runs, December 13, 2026 (FIL-7)

These are the FIL-7 release checks run on **Linux only**: an x86-64 cloud VM
(4 vCPUs, 15 GiB RAM, no swap, virtio ext4 disk), release build of
`dfd0e39`. They do **not** replace the macOS live-volume runs: there was no real user volume, no reboot, and no UI. The
daemon was measured alone, driven over its real loopback IPC. Numbers are not
directly comparable with the macOS/arm64 tables below; where a comparison is
made, the platform difference is part of it.

**Corpus.** `scripts/synth_tree.py --scale 1.75` writes a deterministic
home-folder-shaped tree: 3,603,357 entries on disk, of which the daemon
indexes **2,120,696** in 34,156 directories with its default exclusions
(`node_modules`, `.git`, `target` and the rest of `DEFAULT_EXCLUDED_FOLDERS`).
That is the size of the saved 2,129,454-entry corpus, but a harsher one:
1,899,168 names (89%) are unique against 702,708 (33%), because about 1.3M
entries are hash-named cache blobs and Maildir messages, and the inode/birth
identity columns are real rather than zero. The segment is therefore
**156,845,291 bytes (149.6 MiB)**, 74.0 bytes per entry, against 67.83 MiB for
the saved corpus. The name mix most likely accounts for that, not a format
regression (the format is unchanged since that table). It is still inside the
450 MiB persistent-index gate.

**Harness.** `scripts/qualify_linux.py` is the Linux stand-in for
`scripts/profile.py` (which is macOS-only: libproc and System Events). It
runs the daemon and its segment workers in cgroup-v1 groups, samples `/proc`
every 0.5–1 s, and reads build results from the daemon's own "index
generation published" log lines. "Daemon RSS" is the owner process; "with
worker" is the group's resident set (anon + mapped file). This VM does not
account its virtio disk per cgroup, so disk bytes are device-wide (nothing
else ran). "Cold" means `sync; echo 3 > /proc/sys/vm/drop_caches` in the
guest; the host's cache is out of reach, so cold reads here are likely faster
than after a real reboot on physical storage.

### Full-index startup and idle RSS

Empty data directory, cold page cache, daemon started on the tree, then ten
minutes untouched:

| Measurement | Result | Gate (design-index-v2) |
|---|---:|---|
| IPC endpoint up | 0.06 s | |
| Walk (2,120,697 records, 0 skipped) | 5.6 s | |
| Index ready (walk + build + publish) | 25.9 s | |
| Daemon CPU while indexing, owner / with worker | 116% / 170% | |
| Daemon RSS peak while indexing | 364.4 MiB | |
| Peak with worker (owner + segment worker resident) | 993 MiB | ≤ 1.5 GiB |
| Idle CPU, 600 s | 0.2% | effectively 0% |
| Idle RSS, last minute | **161.6 MiB** (157.0 anon, 4.6 file); 299 MiB after churn (FIL-85) | ≤ 250 MiB |
| SIGTERM to exit | 0.11 s | |

A daemon restarted on the existing index is slower to answer: the endpoint
appears only after the segment is validated, **5.98 s** after launch with a
cold cache (the warm lab load of the same segment is 5.8–6.3 s, so it is CPU,
not I/O). Searches before then fail to connect (FIL-83).

### Startup reconcile rewrites an unchanged index

Every daemon start walks all roots and **rebuilds and republishes the whole
base even when nothing changed**: on the unchanged tree each restart logged a
`Reconcile` build of all 2,120,697 records (32–36 s, about 1.7 cores) and wrote
a new 157 MB generation plus its spool (~350 MB device writes per start).
Only subtree reconciles skip unchanged data. Filed as FIL-82.

### Cold-cache queries

Restart after `drop_caches`, wait for the startup reconcile, then for each of
the 37 fixtures: drop caches, query once over IPC (cold), then best of five
(warm). Times include IPC and result paths, not the UI debounce.

| | p50 | p95 | max |
|---|---:|---:|---:|
| Cold page cache, per query | 3.25 ms | 50.24 ms | 51.98 ms |
| Warm | 1.11 ms | 5.29 ms | 12.25 ms |

The slowest cold queries are short, broad ones (`node`, `.git`, `cache`, `e`,
`png`: 18–52 ms), which read the most cold pages; the first query after a cold
restart took 2.29 ms. The worst cold query is a third of the 150 ms
update-visibility budget; the design sets no separate cold-read gate.

### Sustained compaction

Two runs on the indexed 2.1M tree, simulating a machine that never goes quiet:
a cache-like file write and delete every 2 s, a 5,000-file install every 10
minutes (keeping the newest two), and a 30,000-file unpack deleted straight
away every 30 minutes. One fixture query per second goes over IPC, so search
latency can be split by whether a build is running.

35-minute run (93,299 filesystem operations):

| Measurement | Result | Gate |
|---|---:|---|
| Builds | 8: the startup reconcile (33.5 s), 5 delta flushes (0.03–0.38 s, 140–4,389 records), 1 `MergeDeltas` (3.27 s, 23,336 records), 1 full reconcile after the 30k unpack (36.4 s) | |
| Daemon CPU average, owner / with worker | 2.6% / 3.3% | |
| Device writes | 413 MiB (mostly the one full reconcile) | |
| Daemon RSS average / peak | 270 / 568 MiB | |
| Peak with worker | 1,383 MiB | ≤ 1.5 GiB |
| Search p50 / p95 / p99, no build running | 2.63 / 7.59 / 13.53 ms (2,232 queries) | |
| Search p50 / p95 / p99, during a build | 4.13 / 10.42 / 13.46 ms (41 queries) | |
| p95 during build ÷ p95 otherwise | **1.37×** | < 2× |
| Slowest query, errors | 43.16 ms, 0 errors | |
| Settle (3 min after churn): CPU, RSS | 0.4%, **299 MiB** (224 anon) | ≤ 250 MiB |
| SIGTERM to exit | 0.16 s | |

65-minute run: only the build record from the daemon log survives. A harness bug
crashed the run during its final cleanup, losing the samples and latencies; it
was fixed before the 35-minute rerun. It shows 10 builds in 61 minutes:

- 7 delta flushes, 0.04–1.85 s for 3,610–7,539 records.
- 3 full reconciles of 33.6–36.4 s. Two ran back to back for the first 30k
  unpack and its deletion; one followed the second unpack.

Nothing was rebuilt between bursts. The FIL-27 back-to-back loop does not
recur. The costs that remain:

- Any burst over the 10,000-entry new-tree limit triggers a full reconcile
  of every root, about 350 MiB written each time (FIL-82).
- After churn, the daemon holds about 300 MiB instead of the 162 MiB it
  used fresh (FIL-85).

### Low memory and a larger corpus

Hard memory caps via cgroup, no swap (anonymous memory over the cap is
OOM-killed; file pages are reclaimed). `filex-index-lab` runs, plus the real
daemon indexing the 2.1M tree:

| Workload | Uncapped peak RSS | Succeeds at | Killed at |
|---|---:|---:|---:|
| Daemon first index, 2.1M (owner + worker) | 993 MiB | 1,152 MiB | 1,024 MiB |
| Lab `compact-isolated`, 2.1M (old generation mapped) | 1,060 MiB | 1,280 MiB | 1,152 MiB |
| Lab `mapped` query process, 2.1M | 315 MiB load, 169 MiB warm | 192 MiB | 128 MiB |
| Lab `build-json`, 10.3M | 4,444 MiB | — | not run capped |
| Lab `compact-isolated`, 10.3M | 4,443 MiB | — | 4,096 MiB |
| Lab `mapped` query process, 10.3M | 1,312 MiB load, 639 MiB warm | 768 MiB | 512 MiB |

When the cap is too small the daemon degrades safely but never indexes: at
768–1,024 MiB the segment worker is OOM-killed on every attempt, the owner
survives, status reports `index build incomplete: segment worker failed
(signal: 9 (SIGKILL))`, and retries back off 30 → 60 → 120 → 240 s (FIL-20's
cap). Nothing is searchable meanwhile.

The 10.3M corpus is the same generator at `--records --scale 5` (no
exclusions): 10,317,080 entries, a **655,442,741-byte (625 MiB)** segment,
built in 53 s and compacted in 106.5 s. Builder peaks grow roughly linearly,
at about 450–520 bytes per entry (491–524 at 2.1M, 451 at 10.3M), so at 10M a compaction needs over 4 GiB and the
index exceeds the 450 MiB persistent gate. Design-index-v2 §19 names partial
compaction as the step for that case; filed as FIL-84. Querying the 10.3M
segment (lab, one run each): validated load 27.4–27.7 s; warm RSS 581–639 MiB;
mixed p50 / p95 / p99 2.31 / 12.38 / 48.20 ms; typing 2.55 / 5.56 / 44.52 ms;
slowest fixture p95 63.0 ms (`src`).

**December 28 follow-up (FIL-84), macOS/arm64.** The builder kept a heap string
and two lists per distinct name, and ran its three passes at once over
unpacked columns. Names now live in flat arrays and the columns are packed
before the name index is built. `build-json` on `synth_tree.py --scale 1`
(2,064,026 entries, 1.61M distinct names), same machine, one run each:

| | Before | After |
|---|---:|---:|
| Live heap at its peak (counting allocator) | 688 MiB | 399 MiB |
| Peak memory footprint | 1,065 MiB | 626 MiB |
| Build | 10.3–12.7 s | 11.5–12.3 s |

The segment is byte-for-byte the same (`cmp`), and so is one compacted from
it. The Linux caps above and the 10.3M corpus have not been rerun; at the
same saving, 10M entries would still exceed the 1.5 GiB budget.

**Split base (FIL-84), macOS/arm64.** A base over 1,000,000 records is now
built and served as several segments of at most that many, one after another
in the worker. `compact-isolated` on `synth_tree.py` corpora, release build,
one run each. Resident memory, sampled every 50 ms at 10.3M, and
`/usr/bin/time -l` at 2.06M (owner and worker not told apart there):

| | Whole | Split at 1M |
|---|---:|---:|
| 2.06M entries, peak | 693 MiB | 414 MiB |
| 10.3M entries, worker peak | 1,927 MiB | 836 MiB |
| 10.3M entries, owner peak | 1,451 MiB | 996 MiB |
| 10.3M entries, both at once | 2,253 MiB | 1,672 MiB |
| 10.3M entries, time | 73 s | 68 s |
| 10.3M, mixed searches p50 / p95 / p99 | 0.21 / 6.7 / 28.5 ms | 0.70 / 2.2 / 24.0 ms |
| 10.3M, typing p50 / p95 / p99 | 0.16 / 2.7 / 25.5 ms | 0.56 / 1.2 / 17.5 ms |

Recompacting a split base gives byte-identical files. At 10.3M the two
processes together are still slightly over 1.5 GiB of resident memory, part of
it mapped index pages the system can take back. The first walk of a tree that
size and the Linux memory caps have not been rerun.

### Query engine on the Linux corpus

The lab on the daemon's own 2.1M segment, three runs each, same protocol as
the September 28 table:

| Measurement | Sep 28, macOS, saved corpus | Dec 13, Linux, synthetic corpus |
|---|---:|---:|
| One base segment | 67.83 MiB | 149.58 MiB |
| Validated load, warm cache | 3.07–3.09 s | 5.79–6.25 s |
| Warm query-process RSS | 71.75–72.28 MiB | 169.0–170.9 MiB |
| Slowest fixture's p95 (`mapped`) | 4.23–4.48 ms | 10.69–19.96 ms (`src`) |
| Mixed fixtures p50 | 1.15–1.17 ms | 0.43–0.45 ms |
| Mixed fixtures p95 | 3.30–3.38 ms | 4.13–4.22 ms |
| Mixed fixtures p99 | 4.15–4.32 ms | 10.37–10.63 ms |
| Typing prefixes p50 | 1.49–1.54 ms | 0.28–0.30 ms |
| Typing prefixes p95 | 2.85–2.97 ms | 3.98–4.32 ms |
| Typing prefixes p99 | 6.05–6.22 ms | 6.92–7.87 ms |

`compact-isolated` rebuilt the 2.1M segment byte-for-byte identically (`cmp`)
in 21.5–22.0 s. The median is faster on this VM and the tail slower; the two
runs differ in both machine and corpus, and the cause was not isolated.

### Daemon side of the October 7 session (FIL-27)

`qualify_linux.py scenario` repeats the daemon half of the 7 Oct scripted
session: restart on the existing index with a cold cache, type six queries
prefix by prefix (39 keystrokes, 120 ms apart), create and delete 40k files,
then idle. There is no UI, so its columns and the navigation/100k-folder rows
have no Linux counterpart.

| Phase | 7 Oct daemon CPU / memory / read–write (macOS, `6da8774`) | Dec 13 daemon CPU / RSS avg–peak / read–write (Linux) |
|---|---|---|
| Launch + first 15 s | ~70% / 45 MB / 226 / 32 MB | 98% / 168–271 MiB / 660 / 0 MiB |
| Search as you type | 73% / 67–79 MB / 235 / 32 MB | 237% / 220–264 MiB / 352 / 0 MiB |
| 40k file churn | 96% / 64 MB / 9 / 0 MB | 69% / 291–482 MiB / 0 / 355 MiB |
| Idle afterwards | 97% / 64 MB / 27 / 0 MB | 32% / 257–530 MiB / 0 / 333 MiB |
| Idle, nothing pending | (never idled) | 0.2% / 162 MiB / 0 / 0 (startup run) |

Search-as-you-type answered in p50 **2.71 ms**, p95 16.89 ms, max 24.91 ms over
IPC, while the startup reconcile was building. The FIL-27 loop is gone: after
a quiet period the daemon sits at 0.2% CPU (0.4% and 5 MiB written device-wide
in the 3 minutes after the churn run). What remains busy in
this session is the reconcile on every start (above) and the 40k churn, which
exceeds the 10,000-entry new-tree limit and so falls back to a full reconcile
(32.4 s, ~350 MiB written including the spool) that runs into the idle phase.
Memory is higher than the 7 Oct column because this corpus is 2.1M entries
with 1.9M unique names; that column's corpus size was not recorded.

### Reproduce

```sh
cargo build --locked --release --no-default-features --features index-v2-lab \
  --bin filex-index-lab --bin filex-indexd
python3 scripts/synth_tree.py ~/fxq/home --scale 1.75
sudo python3 scripts/qualify_linux.py startup  --root ~/fxq/home --data ~/fxq/data --idle 600 --cold
sudo python3 scripts/qualify_linux.py cold     --root ~/fxq/home --data ~/fxq/data
sudo python3 scripts/qualify_linux.py scenario --root ~/fxq/home --data ~/fxq/data --idle 90
sudo python3 scripts/qualify_linux.py churn    --root ~/fxq/home --data ~/fxq/data --minutes 65 --settle 180
python3 scripts/synth_tree.py /corpus --scale 5 --records c10m.jsonl
target/release/filex-index-lab build-json c10m.jsonl c10m.fx2
sudo python3 scripts/qualify_linux.py capped --limit-mb 1280 -- \
  target/release/filex-index-lab compact-isolated SEGMENT OUT
```

Raw output is under `target/qualify/` (CSV samples and JSON summaries).

Still owed for FIL-7 on macOS: the live-volume startup/idle RSS, cold queries
after a real reboot, and `scripts/profile.py scenario --cold` / `watch` with
the UI against a current release build.

## Indexed Magic retrieval, September 30, 2026

Magic uses the search engine with exhaustive stopping rules. Its stream now
intersects complete metadata postings in temporary file-ordinal bitmaps. Each
bitmap costs one bit per base entry (about 260 KiB for this corpus) and is never
persisted. Multiple size/date buckets are unioned within a predicate; predicates
are intersected. Exact numeric comparisons reject bucket-edge candidates before
native filenames are decoded.

For nonempty text, metadata sets of at most 4,096 candidates receive direct
literal checks; otherwise complete filename postings are intersected with the
metadata set. Loose signature estimates cannot override this bound and send a
large metadata set through native-name decoding. A single-byte query estimated
to cover at least half the dictionary, without metadata candidates, streams
directly so the preview can stop early without materializing a huge posting set.
There is no 16,384-candidate limit or truncation on literal posting retrieval.
Block signatures are verified against normalized names. Legacy dictionaries
remain supported with cancellable dictionary enumeration.

Small folder scopes retain complete child-range enumeration. Large scopes use
the indexed planner and exact final path checks. Tag membership is also an exact
final path predicate; resolving just one ID per allowed path could miss transient
duplicate paths. Broad unfiltered commands still need catalog enumeration.

The base set excludes every changed ID. The newest overlay version of every
changed record is merged back in stable FileId order, so updates that newly match
are included, obsolete versions are excluded, and tombstones remain effective.
Final path reconstruction rejects descendants of deleted folders. Cancellation
is checked during planning and streaming, and a cancelled query never emits a
successful completion marker. Fuzzy matching and interactive result/work limits
do not enter the exhaustive stream.

The UI still waits for completion before building an executable plan, and still
refuses plans over 1,000 matches. This change does not alter confirmation, identity
checks, the typing debounce, IPC, or the disk layout. It takes effect when the
updated daemon is loaded; no format-4 rebuild is required.

The `filex-index-lab magic SEGMENT` command compares the previous stream and the
indexed stream on twelve public query shapes, three runs each, including
large folder scopes. It follows the UI's
preview cap, compares the first 1,001 IDs/paths/tiers, and reports completion,
records examined and time to first hits. Output contains aggregate values only.
The previous implementation is available only under `index-v2-lab`, not in
production builds. This measures engine streaming, excluding IPC and the UI.

### Magic benchmark results

Same saved 2,129,454-entry format-4 corpus; median of three warm measurements
per query shape, in milliseconds. Both implementations run in the same release
binary with the current text-pool runtime, isolating the retrieval change from
the earlier decompression improvements. No compilation or other validation
processes overlapped these measurements. They are not p95 measurements.

| Selection | Matches | Previous stream | Indexed stream |
|---|---:|---:|---:|
| PDF files | 697 | 1,072.10 ms | 1.29 ms |
| PDF files larger than 10 MiB | 21 | 1,089.11 ms | 0.095 ms |
| Images modified since January 1, 2024 | >1,000 | 9.90 ms | 6.11 ms |
| Files larger than 1 GiB | 36 | 995.93 ms | 0.55 ms |
| Screenshot PNG files | 94 | 1.55 ms | 0.90 ms |
| Names containing `.rs`, larger than 1 MiB | 107 | 1,016.21 ms | 7.47 ms |
| Directory names containing `config` | 864 | 33.19 ms | 13.51 ms |
| Broad single-character literal | >1,000 | 4.43 ms | 3.06 ms |
| PDF files, scoped to the corpus root folder | 697 | 1,094.05 ms | 19.07 ms |
| `config` directories, scoped to the corpus root folder | 864 | 51.43 ms | 31.34 ms |

Two additional no-match extension/date queries fall from about one second to
0.03–0.04 ms. Every fixture has identical preview IDs, paths and tiers. Selective
numeric/posting queries examine only their matching records instead of all
2.13 million entries. Large scopes still spend time attempting bounded subtree
enumeration before choosing the indexed path. Move/copy destination-directory
I/O, plan construction, IPC, and UI debounce are not included in these timings.

All **277 regular tests** pass with one test thread. New full-scan oracle tests
cover intersected filters, numeric bucket edges, missing metadata, non-ASCII
extensions/native bytes, duplicate paths, layered updates, tombstones, deleted
ancestors, complete results beyond interactive limits, cancellation and stale
epochs. The 10,000-file churn/IPC test also passes. All-target compilation,
Windows/Linux cross-checks, formatting and Clippy pass with the previously
recorded lint allowances.

Raw measurements: `target/magic-indexed-corpus-final.jsonl`; tests:
`target/magic-indexed-all-tests-final.txt` and `target/magic-indexed-churn.txt`.
The release binaries remain in `target/index-v4-build/`. The running application's
daemon and live index have not been replaced. The saved segment remains
71,122,454 bytes; these changes do not modify the persisted representation.

## Latency recovery, September 28, 2026

The disk format remains **71,122,454 bytes (67.83 MiB)** for the same 2,129,454
entries. The runtime representation above recovers query speed by keeping the
normalized dictionary decoded and using faster compressed native-name pages.
It deliberately spends more RAM than the earlier size-first implementation.

| Measurement | Earlier format-4 runtime | Current runtime |
|---|---:|---:|
| One base segment | 67.83 MiB | 67.83 MiB |
| Slowest fixture's p95, 37 fixtures × 50 samples | 93.28–105.61 ms | 4.23–4.48 ms |
| Warm query-process RSS, repeated fixtures | 47.25–47.98 MiB | 71.75–72.28 MiB |
| Validated load, warm filesystem cache | 3.30–3.50 s | 3.07–3.09 s |

Each range covers three separate process runs. The earlier column is the saved
September 27 measurement, not a simultaneous comparison under identical machine
load. The current measurements ran without overlapping compilation or other
benchmark processes. They include query planning, catalog lookup and reconstructed
result paths; IPC and the application's 50 ms typing debounce are excluded.

Additional three-run workloads exercise changing queries without first warming
each query repeatedly:

| Workload | Queries per run | Aggregate p50 | Aggregate p95 | Aggregate p99 | Warm RSS |
|---|---:|---:|---:|---:|---:|
| Mixed fixtures | 740 | 1.15–1.17 ms | 3.30–3.38 ms | 4.15–4.32 ms | 71.84–72.42 MiB |
| Typing prefixes | 3,320 | 1.49–1.54 ms | 2.85–2.97 ms | 6.05–6.22 ms | 75.61–76.48 MiB |

First-pass p95 is 3.42–3.64 ms for mixed fixtures and 2.88–3.02 ms for typing
prefixes. The slowest individual prefix has p95 6.59–7.05 ms. These are query-engine
measurements on the saved corpus, not a guarantee for every query or live volume.

The full-corpus comparison passes: every record, all 702,708 ranked names, every
name and metadata posting, the 37 fixture queries at four limits, complete
substring recall and fuzzy candidates match the original FM corpus. All **275
regular tests** pass with one test thread, including compressed-page corruption,
Unicode, native bytes, migration and daemon recovery. The explicit 10,000-file
churn/IPC test also passes (54 concurrent queries); its latency is not used in
the tables because validation/build checks overlapped that test.

One earlier parallel suite run hit an owner-lock restart race in
`self_exclusion_bursts_and_corrupt_generation_fallback` (`os error 35`). The
isolated rerun and subsequent full serial suites pass. This does not establish
that the parallel-test race is fixed; the server's locking code is unchanged.

The isolated production worker rebuilds the saved format-4 corpus in **18.93
seconds** and produces a byte-for-byte identical segment, verified with `cmp`.
The rebuild ran after the other validation processes completed. Its output is
`target/index-v4-latency-rebuild.jsonl`; the segment is
`target/index-v4-latency-rebuilt.fx4`.

Formatting, diff checks, all-target compilation, Windows/Linux cross-checks and
Clippy pass. Clippy retains the two previously documented allowances for
`manual_is_multiple_of` and `question_mark`. Cross-checks are compilation only;
Windows/Linux runtime qualification remains outstanding.

Measurements are in `target/index-v4-latency-{mapped,mixed,typing}-{1,2,3}.jsonl`;
verification and test outputs are `target/index-v4-latency-verify.jsonl`,
`target/index-v4-latency-tests.txt` and `target/index-v4-latency-churn.txt`.
The binaries remain isolated under `target/index-v4-build/`; the running
application and live index were not replaced. Existing format-4 indexes gain
the runtime changes when loaded by the updated daemon, with no index rebuild.

## Earlier size-first format-4 results, September 27, 2026

Same saved corpus: 2,129,454 entries and 702,708 normalized names. Format 4 is
**71,122,454 bytes (67.83 MiB)**, or **33.4 bytes per entry**. That is another
**37.1% reduction** from format 3 and **78.5% below** the original FM segment.

| Measurement | Format 3 | Format 4 |
|---|---:|---:|
| One base segment | 107.84 MiB | 67.83 MiB |
| Two equally sized retained bases | 215.69 MiB | 135.66 MiB |
| Raw native-name text, including compressed page offsets | 21.42 MiB | 7.80 MiB |
| Normalized text, including compressed page offsets | 22.05 MiB | 6.75 MiB |
| Both name-offset columns | 5.38 MiB | 2.28 MiB |
| Metadata postings | 9.92 MiB | 3.88 MiB |
| Name-to-file postings, including offsets | 7.48 MiB | 5.75 MiB |
| Warm query-process RSS | 61.5–61.6 MiB | 47.25–47.98 MiB |
| Slowest fixture's p95 query time, across three runs | 5.25–5.75 ms | 93.28–105.61 ms |

The query runs each use 50 samples for every one of the 37 fixtures. Between 29
and 30 fixtures have p95 at or below 30 ms; the median fixture p95 is 12.47–13.09 ms.
The slowest scans deliberately pay decompression costs to keep the index small.
These are query-engine timings including catalog lookup and reconstructed paths,
excluding IPC and the application's 50 ms typing debounce. Startup validation
and mapping take 3.30–3.50 seconds in the three runs, with warm filesystem caches.

An initial prototype retained a temporary validation allocation in one of three
runs (71.5 MiB RSS versus about 48 MiB). Releasing allocator caches after validation
removed that variation in the three final runs. This remains a macOS measurement;
Windows and Linux are compile-checked, not runtime-qualified here.

The full-record, ranked-name, file-posting, metadata-posting, literal-rank,
substring-recall and fuzzy comparison against the original FM corpus passes. All 274 regular tests pass,
including compressed text crossing page boundaries, non-UTF-8 native bytes,
Unicode search, run cardinality/overflow rejection and old-format migration.
The explicit 10,000-file churn/IPC test also passes (50 concurrent queries,
20.712 ms p95 on that smaller fixture). The binary spool and WAL/recovery
generation policy remain unchanged.

A rebuild from the compressed format takes **24.53 seconds** and produces a
byte-for-byte identical segment, checked against the first format-4 build. This
uses the isolated production worker and retains the old view during construction.
The first conversion measured 53.41 seconds while test compilation overlapped;
that initial timing is not an isolated performance result.

Final query measurements are in `target/index-v4-validated-mapped-{1,2,3}.jsonl`.
The format-4 corpus and verification outputs are `target/index-v4-final.fx4` and
`target/index-v4-final-verify.jsonl`. Rebuild and churn outputs are
`target/index-v4-rebuild.jsonl` and `target/index-v4-churn.txt`. The benchmark
binaries use the isolated
`target/index-v4-build/` directory; the running application's release binary and
live index were not replaced. Existing live generations adopt format 4 after a
rebuild with the updated daemon.

## Earlier format-3 results, September 26–27, 2026

The saved corpus contains 2,129,454 entries including its root and 702,708 unique
folded names. The previous-format segment and the new segment contain identical
records and postings; all 37 fixture queries pass the rank, recall and fuzzy
comparisons described above.

| Measurement | Previous format | Compact format |
|---|---:|---:|
| One base segment | 315.44 MiB | 107.84 MiB |
| Two equally sized retained bases, before updates | ~630.89 MiB | ~215.69 MiB |
| Scratch spool record payloads, excluding the small header | 417.95 MiB JSONL | 176.06 MiB binary |
| Warm owner before 10,000 additions | 137.59 MiB | 61.4 MiB |
| Owner after the additions | 152.62 MiB | 71.3 MiB |
| Owner after first compaction and old-view release | 158.44 MiB | 81.5 MiB |
| Owner after second compaction and old-view release | 150.80 MiB | 77.5 MiB |
| Owner high-water mark | 535.19 MiB | 217.0 MiB |
| Sampled combined owner + worker peak | 1.28 GiB | 575.2 MiB |
| First / second isolated compaction | 26.71 / 26.28 s | 23.77 / 23.22 s |

Disk and spool reductions are 65.8% and 57.9%, respectively. Storage counts are
exact for this corpus. The old lifecycle figures are the September 12–13 baseline
in `index-v2-progress.md`; the compact probe repeats its 37-query warmup,
10,000-addition workload and two compactions without restarting the owner. This
is a storage/query process probe, not a complete live-volume daemon test. The
combined peak is sampled every 100 ms and may miss brief peaks; the owner
high-water mark is separately obtained with `getrusage`.

Initial single-signature prototypes passed top-100 tests but exceeded the 10 ms
target when the daemon requested 202 candidates. Separate boundary signatures,
intersection with full-query signatures and two hashes per gram addressed that
case. Ranked duplicate elimination also uses a set instead of quadratic scans.
Three final warm query-process runs, each with 50 samples per fixture query,
reported worst per-query p95 values of **5.752, 5.432 and 5.251 ms**. These timings
include catalog reads and reconstructed paths, exclude IPC/UI debounce, and meet
the former 10 ms target (now removed). The historical FM query-engine result was 0.375 ms: the
compact representation deliberately trades some latency for space. Warm query
RSS was 61.5–61.6 MiB across the three runs.
The final 10,000-file churn/IPC test passed with 208 queries and 6.649 ms p95; this is
the existing 10,000-file fixture, not a two-million-file live watcher test.

Raw outputs: `target/index-v3-final-{build,verify}.jsonl`,
`target/index-v3-final-mapped-*.jsonl`, `target/index-v3-churn.txt` and
`target/index-v3-lifecycle/compact-*`. The lifecycle runner and process sampler
are retained in `target/index-v3-lifecycle/{src/main.rs,monitor.py}`. All outputs
contain aggregate metrics; the underlying private corpus remains untracked.

Final checks include 269 regular library/integration tests, the explicit churn test,
all-target compilation, and Windows/Linux library cross-checks. Windows checking
uses the installed LLVM resource compiler on `PATH`. Clippy passes with warnings
denied except for two pre-existing lint classes introduced by the current
toolchain (`manual_is_multiple_of` and `question_mark`); unrelated source files
were not changed to address those warnings. Runtime/installer qualification on
Windows and Linux remains separate from cross-compilation.

The final rebuild enumeration/spool cleanup also produced a byte-for-byte
identical real-corpus segment (`target/index-v3-validated.fx3`), compared with
the compact segment that passed full record, posting and query verification.

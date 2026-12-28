# filex — Roadmap (Phase 2 and beyond)

Written 2026-07-17, after Phase 1 completion. This is the working plan for
future sessions — read it alongside `.claude/CLAUDE.md` (conventions,
non-negotiables) and `docs/indexing-architecture.md` (index internals).

## Where Phase 1 ended

Everything in CLAUDE.md's Phase 1 scope is implemented, tested (96 unit
tests + criterion benches), and CI-validated on Windows + Linux runners
(macOS is validated on the dev machine by design — no macOS CI job):

- GPUI shell: virtualized browse + search lists, real text input
  (EntityInputHandler: cursor/selection/clipboard/IME), selection +
  keyboard nav, open-with-default-app, file-type glyphs, lazy image
  thumbnails.
- Index: multi-root, Everything-style core (FRN-keyed on Windows),
  sub-2ms searches at 200k entries via top-K scan, arena compaction.
- Live updates: FSEvents (macOS), fanotify→inotify with degraded
  reconcile (Linux), USN journal / RDCW tiers (Windows).
- Persistence: per-root snapshots, journal-checkpoint replay (FSEvents +
  USN), periodic saves via PersistNow markers.
- Windows service split: `filex-indexd` + named-pipe IPC; the UI runs in
  service mode when the daemon is present, falls back seamlessly.

Known deliberate limitations: non-UTF-8 names browse but aren't indexed;
emoji glyphs stand in for a real icon set; thumbnail decodes are
lazy-by-visibility but not hard-cancelled mid-decode; daemon runs via
Task Scheduler, not yet as an SCM service.

---

## Standing principle from Phase 2 on: performance AND polish

Decided 2026-07-17: alongside the founding "performance is the product"
rule, every Phase 2+ feature should also invest in **animations and
micro-interactions** — the app should feel alive, not just fast. GPUI
supports this natively (`AnimationExt::with_animation`, easings like
`pulsating_between`/`bounce`, SVG transforms via `Transformation`), so
use it:

- Prefer animated SVG assets (spinners, chevrons, state markers) over
  static glyphs as the icon set matures.
- Give interactions feedback: hover/press states, pulsing "building"
  markers, shimmer placeholders while thumbnails decode, smooth
  progress bars on file-operation jobs, eased expand/collapse on
  panels and menus.
- Hard boundary (unchanged): animations stay OFF the latency-critical
  paths — search-as-you-type, list scrolling, and keyboard navigation
  are never gated on or slowed by an animation, and nothing
  layout-animates inside a `uniform_list` row. When in doubt, measure.

## Standing principle from Phase 2 on: reusable components, reviewable code

Also decided 2026-07-17: Phase 2+ code is written to be **reviewed by a
human later**, not just to work. Concretely:

- **Extract reusable UI components** instead of growing `main.rs`
  (already ~1200 lines): a `src/ui/` module family — list rows, icon
  cell, sidebar sections/rows, panels, menus, buttons, the settings
  form controls — each a small, documented, self-contained building
  block styled from shared palette constants. The first Phase 2a
  session should begin by carving the existing render code into these
  before adding features on top.
- **One concern per commit**, with messages that explain why (the
  existing history is the standard to keep). Don't mix drive-by
  refactors into feature commits; land the refactor first, then the
  feature on top.
- **Keep logic out of the view layer** so it stays unit-testable (the
  existing lib/app split is the model — extend it: sort comparators,
  settings, the undo journal all belong in the lib with tests).
- Doc comments on every public component and on anything with a
  non-obvious constraint; consistent naming with the existing code.

## Phase 2a — Explorer capabilities (primary track, macOS-friendly)

Work in this order; each block is roughly one session.

### 0. Carve main.rs into `src/ui/` components (per the reviewability principle)

**Done 2026-07-18.** `src/ui/` now holds theme (shared palette),
list_row, icon, sidebar, top_bar, status_bar (index status lines are
pure, unit-tested functions), pane (empty states), and search_input
(moved into the family). main.rs kept the Workspace state/logic and
shrank to composition of these blocks. Pure refactor, no behavior
change.

### 1. Settings foundation (do first — everything after generates settings)

**Done 2026-07-18.** `filex::settings` (lib, serde/serde_json) persists
the JSON below at `<config_dir>/filex/settings.json`; first launch
migrates and immediately rewrites `roots.list` roots into it, and both
the UI and `filex-indexd` keep reading `roots.list` as fallback for
one version (drop the fallback + `manager::save_roots` next version).
`SettingsStore` (app entity) persists changes off-thread and emits
`Changed`; a settings pane (gear button / cmd-,) swaps into the main
area with toggle rows for the settings consumed today. Logging landed
too: `filex::logging`, tracing → daily-rotated files in
`<data_local_dir>/filex/logs`, all runtime `eprintln!`s replaced.
Pulled forward from block 2: the hidden-files toggle is fully wired
(`Entry.is_hidden`: dotfiles everywhere + FILE_ATTRIBUTE_HIDDEN +
UF_HIDDEN), and hidden files are now hidden by default — a deliberate
behavior change.

- `Settings` struct in the lib; persisted as **JSON** (decision:
  JSON, not TOML) at `<config_dir>/filex/settings.json` via
  `serde`/`serde_json` (approved dependency addition, confined to the
  settings module).
- Single source of truth: fold `roots.list` into it (migrate on first
  load, keep reading the old file as fallback for one version).
- Initial keys (grow as needed):

```json
{
  "version": 1,
  "roots": ["/Users/example"],
  "show_hidden_files": false,
  "sort": { "by": "name", "ascending": true, "directories_first": true },
  "confirm_delete": true,
  "delete_to_trash": true,
  "thumbnails_enabled": true
}
```

- Workspace subscribes to settings changes (same event pattern as
  SearchInput). Settings UI = popup/pane in gpui; check gpui-component
  for form widgets before hand-rolling (CLAUDE.md rule).
- Structured local logging in the same session: `tracing` +
  rotating file in the data dir, replacing scattered `eprintln!`s.

### 2. Sorting + breadcrumbs (small, warm-up for list UI work)

**Done 2026-07-18.** `listing::sort_entries` orders by the persisted
`SortSettings` (name/size/modified/kind; descending reverses only the
primary key, directories-first grouping and name tie-breaks survive).
`Entry.modified` comes from the metadata already fetched for sizes —
one stat per entry in browse, as planned. Browse shows Name | Modified
(compact relative age via `format_modified`, no date-crate dep) | Size
with clickable headers that select-or-flip the sort through the
settings store. Kind sorting has no header (no column to hang it on) —
expose it in the block-4 context menu. Breadcrumbs replaced the path
text: `listing::path_segments` + `ui::top_bar` strip, middle segments
eliding to "…" on deep paths. Hidden-files toggle had already landed
with block 1.

### 3. File operations (the big block; likely 2+ sessions)

**Done 2026-07-18 (slices 3–4 closing it out):** copy/cut/paste with
the standard keys is the copy/move gesture (shared with text editing
by propagation: the empty search input bubbles cmd-c/x/v to the
workspace; paste falls back to paste-to-search). Occupied
destinations open a conflict dialog (ui::modal) offering Cancel /
Keep Both (`ops::next_free_name`, Finder-style "name 2") — **no
Replace option yet**: overwrite needs compound undo (trash the loser
first, then move), noted below as the one open item. Copies/moves run
as background jobs (`ops::apply_with_progress`: atomic byte progress,
1MiB chunked cancellable copies that preserve permissions, partial-
destination cleanup, typed OpCanceled) with a jobs bar showing live
progress and a cancel control. Drag-and-drop as a second move gesture
is unscheduled polish.

**Progress 2026-07-18 (slice 2):** delete-to-trash with undo. Trash
crate evaluated per the plan: it does delete+restore on Windows/Linux
(`os_limited` — deleted items matched in the trash listing, stored as
identity handles, restored through the OS), but can't undo on macOS
(Finder path = osascript + permission prompts; its NSFileManager path
discards the resultingItemURL). So macOS got a small hand-rolled
NSFileManager backend (objc2-foundation) that keeps the trashed URL —
restore is a rename back, verified against the real Trash on the dev
machine. UI: cmd-backspace / ctrl-delete with a two-press confirm
honoring confirm_delete (modal dialog can replace it when conflict
prompts land); plain Delete is unusable while the search input is
always focused — revisit focus. delete_to_trash setting is
deliberately unconsumed (there is no permanent-delete path).

**Progress 2026-07-18 (slice 1 of 2+):** `filex::ops` in the lib —
`apply` for Move/Copy/Rename returning an `AppliedOp` that `undo`
reverses (copy-undo removes the copy; cross-device moves fall back to
copy+delete; existing destinations are errors, not prompts, for now),
plus the bounded `Journal` undo stack — all unit-tested. First UI
consumer: rename-in-place on F2 (SearchInput reused as the row
editor, enter commits / escape cancels via a new Dismissed event) and
cmd-z / ctrl-z undo. Still to do in this block: delete-to-trash
(trash-crate evaluation), copy/move UI (needs a destination gesture —
paste or drag), conflict prompts (skip/overwrite/rename), and the
background job queue with progress + cancellation for long copies.

- Ops: copy, move, rename, delete. Architecture note: ops never touch
  the index — watchers pick up the changes as deltas automatically.
- **Undo** via an operation journal storing inverses (move A→B ⇒ move
  B→A; copy ⇒ delete-the-copy). Delete must go to **trash** to be
  undoable: evaluate the `trash` crate before hand-rolling per-OS
  backends (macOS NSFileManager, Windows IFileOperation/Recycle Bin,
  Linux freedesktop trash spec).
- Long operations = background jobs with progress UI, cancellation,
  and conflict prompts (skip/overwrite/rename). Job queue lives beside
  the executor patterns already in main.rs.
- Rename-in-place UI can reuse the SearchInput element.

### 4. Context menus

**Done 2026-07-18.** gpui-component evaluated and declined (it tracks
gpui's git head; filex pins crates.io gpui 0.2 — not worth the widget
tree for one menu). `ui::menu` is a hand-rolled anchored popover:
click-anywhere/escape closes, viewport-clamped anchor, 120ms
ease_out_quint fade-in (polish principle: animation on the popover,
never in list rows). Browse rows get Open / Rename / Copy / Cut /
Copy Path / Index This Folder / Move to Trash; search results swap
Rename for Reveal in Folder; sidebar roots get Remove from Index
(drops the LiveIndex → watcher stops, snapshot saves). Menu actions
reuse the keyboard's op/journal paths, so they all undo. Kind sorting
still isn't exposed here — add it if anyone misses it.

**Windows 11 parity, 2026-10-19 (FIL-41).** What a menu contains now
comes from `filex::context_menu` — pure, GPUI-free, unit-tested — and
`ui::menu` only draws its rows; `workspace::menus` is the controller.

- *Layout:* Windows 11's icon bar (Cut, Copy, Rename, Share, Delete —
  label as tooltip) above labelled rows with a leading icon column,
  right-aligned shortcut hints (read from the shortcut registry, so user
  overrides show) and a chevron on submenu rows. The trash verb says
  "Delete" on Windows and "Move to Trash" elsewhere.
- *File/folder menu:* Open, Open With ›, Reveal in Folder (search),
  Add to / Remove from Favorites (folders; was Pin to Sidebar), Compress
  to ZIP File, Copy as Path (Ctrl+Shift+C / ⌥⌘C), Index This Folder,
  Folder Icon…, Open in Terminal (folders), Properties (Alt+Enter / ⌥⌘I).
- *Background menu* (right-click empty space; clears the selection like
  Explorer): View › (List/Grid), Sort By › (Name, Date Modified, Type,
  Size; Ascending/Descending — Type sorting finally has a home), New ›
  Folder (creates "New folder", then renames in place), Paste (when the
  clipboard holds files), Open in Terminal, Properties.
- *Hover submenus:* rows open their submenu after the pointer rests
  300 ms (`SUBMENU_HOVER_DELAY`; Windows' MenuShowDelay is 400) and an
  open one closes after resting on another row; reaching the submenu
  cancels a pending close, so diagonal travel works. `HoverIntent` is
  ticket-based so a stale timer never acts; a per-menu serial stops a
  timer from a closed menu touching the next one. Clicking a submenu row
  still opens it at once. The Open With app list is looked up off the UI
  thread as a file's menu opens, so hovering it is instant.
- *Keyboard:* an open menu takes focus under the `ContextMenu` key
  context (deeper than `Workspace`, so it wins over list navigation):
  Up/Down move with wrap, Left/Right move along the icon bar, Right opens
  a submenu and highlights its first row, Left closes it, Enter/Space
  activate, Escape closes one level. Focus returns where it was on close
  unless the action moved it (rename).
- *Per-OS:* Properties is the Shell's dialog on Windows
  (`SHObjectProperties`, `SHMultiFileProperties` for a selection, run on
  a short-lived STA thread); macOS/Linux open Filex's details panel —
  revisit with Finder's Get Info (AppleScript/`NSWorkspace`) and a
  freedesktop `FileManager1` call if users want the native sheet. Share
  is the WinRT share sheet (`IDataTransferManagerInterop`; files only,
  `StorageFile`s resolved on a worker thread behind a deferral); on
  macOS it is `NSSharingServicePicker` (AirDrop, Mail, Messages…); hidden on
  Linux (no standard sheet). Open in Terminal: `wt -d`, else a PowerShell console;
  Terminal.app; `$TERMINAL`, `x-terminal-emulator`, then common emulators
  started in the folder. Compress to ZIP is cross-platform (`zip` crate,
  Deflate via the existing `flate2` backend): a cancellable job named
  after the right-clicked item, never leaving a partial archive.
- *Undo:* New Folder and Compress record `AppliedOp::Created`; undo moves
  the item to the trash (it may have gained contents since).
- *Group By (FIL-42):* None, Name, Date Modified, Type or Size, saved with
  the sort. Sections come first in the sort order, so each is one contiguous
  run (`listing/group.rs`) and the list and grid stay virtualized. A
  section's order flips only when the sort uses the same key.
- *Left out on purpose:* shell-extension entries (Open with Code, Ask
  Copilot, Edit in Notepad, Show more options, Send to My Phone) per the
  standalone-app rule.
- *Share on Network… (FIL-43):* on a folder, opens the OS's own sharing
  settings: the folder's Sharing tab on Windows (`ShowShareFolderUIW`), System
  Settings › Sharing on macOS (no per-folder API without an administrator).
  Hidden on Linux, where desktops have no common one. Filex never sets
  permissions itself. OneDrive's "specific people" sharing is left out: it is
  only reachable as a shell extension.
- *SFTP and FTP servers (FIL-69 to FIL-75):* built 2026-12-28. Servers open as
  folders, with sign-in, transfers, editing and previews. Decisions and limits:
  `design-remote-fs.md`.

## Phase 2b — Finish the Windows story (parallel track; needs Windows hardware or CI-driven iteration)

Sequence matters here:

1. **SCM service wrapper** for `filex-indexd` using the
   `windows-service` crate (StartServiceCtrlDispatcher, stop/shutdown
   control codes → clean LiveIndex drop so snapshots save). **Done.**
   `filex-indexd` now attaches to the SCM via `service_dispatcher::start`
   and runs a control handler: Stop/Shutdown set a flag and self-connect
   the pipe (`wake_pipe_server`) so the now-interruptible
   `run_pipe_server` returns and the `LiveIndex`es drop (snapshots save);
   the service reports Running→Stopped. When *not* launched by the SCM
   (dev run / legacy Task Scheduler), it falls back to console mode
   (`ERROR_FAILED_SERVICE_CONTROLLER_CONNECT`). Compiles for the Windows
   target (`--no-default-features --bins`); runtime install/start/stop is
   verified with the step-2 MSI on a Windows runner.
2. **MSI installer** via WiX (`cargo-wix`): installs app + service with
   ServiceInstall/ServiceControl tables — the one-time-admin-consent
   moment that gives standard users the USN fast path forever. CI's
   Windows runner can build and smoke-test the MSI (install, query
   service, uninstall). **Authored (`wix/main.wxs`) + CI-validated.** The
   MSI installs `filex.exe` + `filex-indexd.exe` under `Program Files`,
   registers `filex-indexd` (auto-start, LocalSystem) via ServiceInstall,
   and Stop+Removes it on uninstall (ServiceControl). The `msi` CI job
   (windows-latest) installs WiX 3, builds via `cargo wix`, and
   smoke-tests install → `sc query filex-indexd` → uninstall.
   Not built/run locally (WiX + Windows only) — validated in CI.
   **Start-on-install is enabled**: the service reports RUNNING before it
   bootstraps (so the install returns promptly), and its (walk) bootstrap
   is now cancellable (`start_live_index_cancellable` /
   `IndexSource::bootstrap_cancellable`, plus a between-roots check in
   `filex-indexd`), so an uninstall-time stop no longer waits on the whole
   initial index. USN-fast-path bootstrap is seconds, so its stop latency
   is already small; the cancellation covers the slower walk fallback.
3. **Code signing** (Azure Trusted Signing) to pass SmartScreen, then a
   **winget** manifest. Auto-update: built 2026-10-14 as the demand-start
   `filex-updater` service ([design-updater.md](design-updater.md));
   Velopack is no longer planned.
4. Run the `#[ignore]`d full-volume MFT bootstrap test on real hardware
   once (`cargo test -- --ignored`).

## Phase 2c — Telemetry (decided stance; implement late in Phase 2)

Privacy stance is settled — this app sees filenames, and filenames are
private:

1. Local structured logs first (ships with Phase 2a block 1). **Done.**
2. Panic-hook crash logs + reporting. **Done** — see
   `docs/design-telemetry.md`. A chained panic hook captures each crash
   into a scrubbed `CrashReport` (never paths/filenames/tags/queries) in a
   local queue, drained on the next launch. Consent ended up
   **on-by-default with a Settings toggle** (opt-out), an owner decision.
3. Remote metrics and product analytics. **Done 2026-11-28** (owner
   decision, superseding "opt-in only, aggregates only"): PostHog replaced
   Sentry for error tracking *and* usage analytics. Anonymous events whose
   properties are typed numbers, bools and fixed labels, so paths, file
   names, queries and tags can't be sent. Same `share_diagnostics`
   consent, now applied live. Catalog and invariants in
   `docs/design-telemetry.md`.

## Phase 2e — Search ranking ("Tier 0", 2026-07-26)

Design doc: **docs/design-search-ranking.md**. Came out of asking whether
to add local vector embeddings for an "AI feel"; embeddings were deferred
(filenames are poor embedding input, the index would grow ~15×, and query
inference lands on the keystroke path) in favour of the ranking work that
delivers most of the same perceived intelligence for none of the cost.

1. **Frecency store** (`src/frecency.rs` + reworked `src/recents.rs`) —
   exponentially-decayed visit weights, 30-day half-life, parent-directory
   credit, legacy `recents.json` migration. **Done.**
2. **Fuzzy matching** (`src/fuzzy.rs`) — subsequence/acronym matching
   (`dsr` → `Design System Review.pdf`), run as a *gated second pass* so
   the common keystroke stays on the untouched literal path. **Done.**
3. **Stage-B re-rank** (`index::manager::search_all`) — overfetch, resolve
   paths for candidates only, apply the frecency boost within match tier.
   **Done.**
4. **Natural-language phrases → filter chips** (`src/phrases.rs`) —
   `photos from last week` → `kind:image` + `modified:…`, riding on the
   existing `search_filter` grammar, each expansion shown as a removable
   chip. **Done.** Seasons and bare month/year words are deliberately not
   recognized (see the design doc).

Gap: service-backed search (Windows + `filex-indexd`) ranks without
frecency, since visit history is private and never crosses the pipe.

## Phase 2f — Magic mode (NL command search, 2026-07-28)

Design doc: **docs/design-magic-mode.md**. Partial reversal of the
2026-07-21 "no AI affordances in the search bar" decision (see that
doc's "Relationship to prior decisions" section for exactly what is and
isn't reopened). Adds a second search-bar mode, auto-selected (no
manual toggle) by a cheap n-gram intent classifier: filename-shaped
queries behave exactly as today, command-shaped queries ("delete
screenshots older than 30 days") surface a reviewable, undoable
multi-step plan built from the existing `search_filter`/`phrases.rs`
grammar and `ops::FileOp`/`Journal`. No embeddings, no model on the
keystroke path. Not started.

## Phase 2g — Drop-in replacement (started 2026-10-27)

Filex as the default file explorer (folders, drives, Win+E) and in place
of other apps' Open/Save dialogs, both opt-in under Settings ›
Integration. This deliberately opens two pieces of Phase 3's "shell
integration"; Explorer plugins stay out. Design, limits and per-OS plan:
**docs/design-default-explorer.md**.

## Phase 2h — Just in (first version 2026-12-28)

A page in the sidebar listing the files that arrived in the last week,
anywhere, until each is moved or told to stay. Rule-based, from the index:
`src/just_in.rs` says what counts, `src/workspace/just_in.rs` is the page.

- Counts a file as new by its creation time, so a file moved in or unpacked
  with an old date is missed. macOS has a "date added" that would fix this.
- Skips source checkouts, folders that are themselves new (unpacked archives,
  package downloads), app data, and, outside Downloads, Desktop and home,
  code and unknown file types.
- Suggests a folder for a file once files alike (shared words in the name, same
  type) went there (`src/habits.rs`): two of the last five alike, or four of
  five when only the type matches. Learned from moves made in Filex only, kept
  as words, type and folder in `habits.json`. Enter accepts; "Put N Away" takes
  every suggestion as one undoable action.

## Phase 2i — The shelf (first version 2026-12-29)

Files gathered from any folder (drag, S, or "Add to Shelf"), kept in a bar at
the bottom while browsing on, then moved, copied, zipped, shared or dragged out
together (`src/workspace/shelf.rs`). It holds paths; nothing on disk changes
until an action runs. Moved and deleted items leave it, renamed ones are
followed. For the session only: it is empty after a restart.

## Phase 2j — Find files from any app (first version 2026-12-29)

A system-wide shortcut (⌥⇧Space on macOS, Ctrl+Alt+F elsewhere) opens a small
search panel over whatever is in front: Enter opens a file, ⌘/Ctrl+Enter shows
it in Filex, and a row can be dragged into another app
(`src/workspace/anywhere.rs`). Off until switched on in Settings › Integration.

- While on, Filex keeps running after its window closes; ⌘Q/Ctrl+Q quits it.
  An update that installs on exit therefore waits for a real quit.
- It doesn't start at login, so the shortcut works only once Filex has run.
- Not offered on Wayland, which has no plain system-wide shortcut. No
  drag-out on Linux. The panel opens on the main display only.

## Phase 3 — Future (unchanged, still out of scope)

Semantic search / embeddings, content extraction (OCR, PDF), local ML
inference, shell integration. Do not start these; flag drift per
CLAUDE.md. Phase 2 quietly serves this phase anyway (settings surface,
service split, perf telemetry). If embeddings are revisited, the cheap
shape and the recall bar they must clear are written down at the end of
docs/design-search-ranking.md. (Magic mode's classifier/grammar, Phase
2f above, is not part of this gate — it's the same cost class as the
already-shipped frecency/fuzzy/phrases work; only Magic mode's deferred
LLM fallback would cross into this territory, and it has its own gate
in design-magic-mode.md §4.)

## Phase 2d — UI overhaul (planned 2026-07-21)

Full plan in **docs/ui-enhance-roadmap.md**: theme system + light
theme + typography, real SVG icon set, multi-select, grid/card view,
preview/details panel, tabs, sidebar upgrade (favorites/recents/
drives), then the metadata tier (tags, search filter chips — each
behind a design doc). AI search and cloud/collab features explicitly
excluded. Runs as the primary macOS-friendly track now that Phase 2a
is done; Phase 2b remains the parallel Windows track.

## Also on the radar (unscheduled)

- Real icon set replacing emoji glyphs — folded into Phase 2d block 2
  (see docs/ui-enhance-roadmap.md).
- Manual UX pass on macOS + release packaging (.app bundle) — dogfood
  feedback should reorder Phase 2a items freely.
- Thumbnail hard-cancellation + disk cache if profiling ever shows the
  soft approach hurting.
- gpui version bumps: gpui is pre-1.0; expect breaking changes on every
  upgrade and always re-check APIs against the pinned version's source.

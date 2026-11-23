# Folder Input Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rezzer converts a whole folder or ZIP archive into a converted collection on disk (OKF Markdown per file, overviews per level, a journal for resume and re-run). An agent then moves through it with `overview`, `list` and `read` from the CLI and the stdio MCP server.

**Architecture:** A new crate `rezzer-collection` holds the walk (folder and ZIP), collection names, the journal and run state, the convert engine (a worker pool of std threads over `Pipeline`), overviews and navigation, and the progress model. `rezzer-pipeline` gains a public folder handle with atomic writes and a per-unit entry point (`Pipeline::run_into`). `rezzer-render` writes the unit keys and the overview and not-read pages, so readers still never write Markdown. `rezzer-cli` adds `convert` and the navigation commands. `rezzer-mcp` adds a job registry, the `job` tool and the three navigation tools.

**Tech Stack:** Rust 1.99.1 (edition 2024). Existing pinned crates only: rustix (fs), zip through `zipguard`, serde/serde_json, sha2, unicode-normalization, tokio (adds the `signal` feature in rezzer-cli), rmcp 3.11.0. No new external crate.

**Spec:** /Users/jordi/git/rezzer/docs/superpowers/specs/2026-10-20-rezzer-scale-design.md (cut by /Users/jordi/git/rezzer-code/docs/superpowers/plans/2026-11-23-rezzer-0-2-0-roadmap.md, "Folder input cut"). The layout must leave room for /Users/jordi/git/rezzer-code/docs/superpowers/specs/2026-11-23-rezzer-mail-design.md sections 4, 6 and 6a.

**Precondition:** The dependency update (`chore/deps-0.2.0`: rmcp 3.11.0, zip 9.6.1) is merged into the integration branch `fix/pdf-code-blocks` before Task 1 starts. This plan names the rmcp 3.11.0 API.

**Size:** 16 tasks (9 and 14 are split into a and b to keep each dispatch at 2 to 4 items). That is over the 12-task line, so the controller may run it as two plans: **Part A** (Tasks 1 to 8: folder conversion as a library, fully tested) and **Part B** (Tasks 9a to 14b: ZIP, progress, CLI, navigation, MCP). Part A ends in a working, tested state on its own.

---

## Rulings on the open questions (2026-11-23)

- Q4, Jordi: `rezzer read <dir> <address>` (two arguments) reads a converted document; `rezzer read <file>` stays as today.
- Q1 to Q3 and Q5 to Q16, controller: each recommendation below is taken as written. Reasons: Q1 keeps run files and removed documents out of a Crystalline import; Q2 and Q14 keep every permalink unique and leave `mail` and `attachment` to the mail plan; Q3 and Q6 keep re-runs byte-stable; Q12 is Jordi's "archive uploads" in the 0.2.0 scope. Cost if wrong: a later rename of a run file or a changed default, each one task.
- Execution: two parts. Part A is Tasks 1 to 8 (a working, tested library for folders); Part B is Tasks 9a to 14b. The dependency update (rmcp 3.11.0, zip 9.6.1) is merged into the integration branch before Task 1.

## Open questions for the controller

Each has a recommendation. The tasks below are written to the recommendation. If the controller rules otherwise, the named tasks change.

**Q1. Where the run's own files live (changes Tasks 4, 7, 12).** Spec section 5 puts `_run.json`, `_journal.jsonl` and `_removed/` next to the units. Crystalline's importer (`crates/core/src/import.rs`, `collect_entries`) skips only dot-directories. It copies every file that is not Markdown into the domain as it is, and it imports every `.md` it finds. So the mail design's pipeline, which imports `<output>`, would copy the journal and the run file into the knowledge base and re-import the removed documents from `_removed/` as live ones. **Recommendation:** keep the run state in a dot-directory `<output>/<run>/.rezzer/` with `run.json`, `journal.jsonl`, `lock`, `tmp/` and `removed/`. `_overview.md` and `_not-read.md` stay where the spec puts them, because they are knowledge and should be imported.

**Q2. Sibling name collisions (changes Task 3).** Crystalline's permalink is `slugify(path)`: lowercased, every run of characters outside `[a-z0-9-]` becomes one `-`, and leading and trailing `-` are trimmed (`crates/core/src/address.rs`). So `Report.pdf` and `report.pdf`, `a b.pdf` and `a_b.pdf`, and a source file `overview` next to `_overview.md` all get one permalink. On APFS, case and NFC/NFD variants also land on one file. **Recommendation:** within one level, group siblings by the Crystalline slug of their output leaf. Every member of a group of two or more gets `-<name hash>`. A leaf whose slug equals a reserved slug (`overview`, `not-read`, `not-read-<digits>`) always gets the hash. The rule depends only on the set of siblings, never on walk order. Its one cost: adding a colliding sibling later renames the old one, which the re-run reports as removed plus new. That is rare (case variants) and honest.

**Q3. The whole container's hash in a member's frontmatter (changes Tasks 2 and 9b).** Spec section 5 asks each unit to carry "SHA-256 of the whole source". For a ZIP member, the archive's hash changes whenever any member changes. Every member document would then be rewritten, which breaks "only changed units converted" and the mail design's anti-goal "a re-run that changes a document without a change in the mail". **Recommendation:** a member's `source_sha256` is the member's own hash, `container` is the archive's path and `container_member` is the member path. The archive's hash goes into `run.json` and the root overview only.

**Q4. `rezzer read` already exists (changes Task 13).** Spec section 7 names `rezzer overview|list|read <dir> [<address>]`. `rezzer read <file>` (alias `rez`) reads one file today and takes exactly one positional argument. **Recommendation:** `rezzer read <dir> <address>` with two positional arguments is navigation, and `rezzer read <file>` with one stays as today. A directory with one argument gets the message "<dir> is a folder: give an address to read (rezzer list <dir>), or convert it with rezzer convert". Alternative if the controller wants no overloading: a new verb `rezzer page`.

**Q5. MCP progress and tasks (changes Task 14a).** `rez` returns the job id at once, so its progress token ends with that answer. rmcp 3.11.0 has the SEP-2663 tasks extension (`CreateTaskResult`, `enable_tasks`), but only as a negotiated extension. **Recommendation:** add a `job` tool (`job_id`, optional `cancel`, optional `wait_seconds` 0 to 50). While it waits, the tool sends `notifications/progress` on the `job` call's own progress token (`context.meta.get_progress_token()`, `context.peer.notify_progress(ProgressNotificationParam::new(token, done))` with `total` and `message` set). The cap of 50 s keeps a call under the 60 s tool timeout that many clients use. MCP Tasks are left out of 0.2.0 (listed in "Left out").

**Q6. `generated.at` and byte stability (changes Task 1).** Every render stamps `generated: { by, at }` with the current time, so a re-run that writes again changes bytes. **Recommendation:** every Markdown write that replaces a file compares the old and new bytes with the `generated:` line of the leading frontmatter left out. If they are equal, the old file stays untouched. This also applies to today's single-file `-o`, so a second `rezzer read x.pdf -o out` keeps the old time. Assets are compared byte for byte. `run.json` (times, counts of the last run) is not byte-stable and is excluded from the idempotency test. The journal is byte-stable, because unchanged units add no line and compaction sorts.

**Q7. How a re-run decides "unchanged" (changes Tasks 4, 6 and 9b).** **Recommendation:**
- A file unit is unchanged when size and modification time (nanoseconds, from the open handle) match its journal entry, its reader id and version match, and the run's settings fingerprint matches. Its bytes are not opened or hashed. A changed stamp means a convert, and the write-if-changed rule keeps identical output untouched.
- A ZIP member uses member path, CRC-32, compressed and uncompressed size from the central directory.
- The settings fingerprint is the SHA-256 of `rezzer_pipeline::VERSION`, the output-changing request options (part size, table style, notes, sections, math, sheets) and the serialized `Limits`. It never includes `BUILD_ID`, so a dev build does not re-convert everything.
- The archive file itself is hashed once per run (spec section 8).

**Q8. Hidden entries (changes Tasks 5 and 9b).** A folder often holds `.git/`, `.DS_Store` and `__MACOSX/` (in ZIPs). **Recommendation:** entries whose name starts with `.`, and `__MACOSX` folders in a ZIP, are not walked. Each one is a not-read line ("hidden, not read; use --include-hidden") at its level, without descending into it. `--include-hidden` (CLI) and `include_hidden` (MCP) walk them. Nothing is silent.

**Q9. The walk interface (changes Tasks 5, 6 and 9b).** Spec section 9 proposes a streaming `ContainerReader::walk` into a `UnitSink`, "left to the plan to refine". Names need the full sibling list (Q2), and the progress total needs the count. **Recommendation:** a two-phase model. First a metadata-only walk returns a `Walked` list: names, stamps and losses, with no file opened for its content. Then the engine diffs it against the journal and feeds a worker pool. A ZIP is found by content when its file is opened. It then becomes a level, and its central directory is walked as a nested `Walked`. The `ContainerReader` trait is kept as that shape, so the mail plan adds mbox and Maildir walkers behind it.

**Q10. Crate split (spec section 14 leaves it open).** **Recommendation:** one new crate `crates/rezzer-collection` (walk, names, journal, run state, engine, overviews, navigation, progress). The in-process job registry lives in `rezzer-mcp` (`src/jobs.rs`), because only the MCP server has jobs. The core spec's name `rezzer-jobs` is not used, since jobs are a small part of this crate.

**Q11. `rezzer convert <file>` that is neither a folder nor a ZIP.** **Recommendation:** fail with "<file> is one file: read it with rezzer read <file> -o <dir>". A single mail with an output folder comes with the mail plan (mail design section 3).

**Q12. ZIP as an MCP `file` data URI with `output_dir` (Jordi, engram 0-2-0 scope: "local folders for the CLI and MCP, and archive uploads").** The roadmap cut leaves out server-mode upload. A ZIP given inline over stdio is not server mode, and the ZIP walker works on any `Read + Seek`. **Recommendation:** in scope, in Task 14a (one item). The run identity is the archive's SHA-256 plus its data URI name.

**Q13. Journal durability.** **Recommendation:** each unit file is written to `.rezzer/tmp/`, synced (`fsync`), then renamed into place (`renameat`). New files are linked in with `linkat`, so a file that appeared meanwhile is never replaced. The journal is synced every 64 lines or after 1 s, whichever comes first, and at the end. A crash loses at most the last unsynced journal lines. Their units are converted again, and the write-if-changed rule keeps their bytes. This bounds the fsync cost for 100,000 units.

**Q14. Run folder name and the output folder name (mail room).** **Recommendation:** the run folder is `<output>/<run leaf>/`. The leaf follows the level-name rule of Task 3, with `mail` and `attachment` as reserved slugs at the output root, so a source folder named `mail` becomes `mail-<hash>/` and never lands on the mail design's `<output>/mail/`. An output folder whose own name is `mail` or `attachment` (any case) is refused now (mail design section 4), because the import strips a leading permalink segment equal to that name.

**Q15. Overview size against Crystalline's 10,000-token budget for `type: source` (changes Task 8).** Spec section 6 wants the first page of the children listing (100 rows) plus the capped lists in every overview. With long names that can pass 10,000 tokens, and an import would then report an over-budget engram. **Recommendation:** Task 8 has a worst-case test (100 children with 120-byte names, every capped list full) that must stay under the default part size of 10,000 tokens. If it fails, the overview shows the first 50 children and links `rezzer list` for the rest. That departs from the spec's "first page", which is why it is a question.

**Q16. Removing outputs that sit outside the run folder (mail room, changes Task 7).** `removals` counts only this run's journal. Two runs in one output root that share a file under `mail/` or `attachment/` could let one run move away a file the other run still names. **Recommendation:** in 0.2.0 a removal only moves paths under this run's own folder. Counting across runs goes to the mail plan, which is the first to write outside a run folder.

---

## Global Constraints

- License MPL-2.0. Link only MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 or similar. No new external crate in this plan; `cargo deny --all-features --locked check` stays clean.
- No external processes. Every step runs in-process. Never run code from a file.
- Dependencies pinned exactly (`crate = "=x.y.z"`) through `[workspace.dependencies]`. A new feature of an existing crate (tokio `signal`) is added in the crate's own `Cargo.toml`.
- Rust 1.99.1 (`rust-toolchain.toml`). Do not move to 1.100.x.
- Archive and folder input is untrusted: every limit is named, has a reason in a comment and has a test that moves it both ways.
- Output frontmatter follows OKF v0.2 and stays compatible with Crystalline's engram frontmatter: OKF keys first, then Rezzer's snake_case keys. Values from files are double-quoted and escaped through `rezzer_render::frontmatter_value`. No `permalink`, `recorded_at` or `verified` key.
- Output is always UTF-8. Names in output follow `main_name` and `folder_stem` (NFC, Windows-legal names, name hash).
- Links between units, levels and overviews are relative Markdown links. No `rezzer://run/` URIs in output.
- Rezzer never changes the source. Source files are opened read-only and never through a symlink.
- Every unit and every not-read entry is traceable: a unit names its source path (and member path); a not-read line names where, what and why.
- Overviews hold counted facts only, no prose. Every list is capped at 20 entries, then "and N more".
- No em dash or en dash in any file, code comment, message or doc. Use a plain hyphen.
- Commit messages: plain conventional commits. No AI attribution, no co-author trailer, no generated-with line.
- Commits use the controller's commit form with the leak check. Commit after each task.
- Long commands run in the foreground with `timeout: 600000`. Check `pgrep -fl cargo-nextest` before a test run. Never background a build or test, and never end a turn waiting for one.
- Tests count work (units read, lines appended, readings), never wall time.
- Toolchain: `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` before cargo.
- Gate per task: `cargo nextest run -p <crates touched>`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`.

## Review Focus

1. **The output folder inside the source folder** (`rezzer convert . -o ./out`). The walk must skip the output folder (matched by device and inode of its open handle), not convert its own output again and again. Test: Task 5 `output_inside_source_is_skipped`.
2. **A file deleted, replaced by a symlink, or growing between the walk and its read.** That unit becomes a not-read line with the reason, and the run goes on. Test: Task 6 `a_file_swapped_for_a_symlink_after_the_walk_is_not_read`.
3. **Two runs on one output folder at the same time** (two terminals, or the CLI and the MCP server). The second is refused with a message naming the run folder, and nothing of the first is touched. Test: Task 4 `a_second_lock_is_refused`, and Task 11 `two_converts_on_one_output_refuse_the_second`.
4. **Siblings that differ only in case, in NFC/NFD form or in punctuation** (`Report.pdf`, `report.pdf`, `a b.pdf`, `a_b.pdf`). They get distinct addresses and permalinks on every file system, the same on every run. Test: Task 3 `slug_collisions_hash_every_member`.
5. **Navigation addresses that try to leave the output** (`..`, an absolute path, a backslash, a symlinked folder planted inside the output). They are refused with a message, and nothing outside is read. Test: Task 12 `addresses_that_leave_the_output_are_refused`.

---

## File Structure

New crate `crates/rezzer-collection` (workspace member, `#![forbid(unsafe_code)]`):

| File | Responsibility |
|---|---|
| `Cargo.toml` | deps: rezzer-model, rezzer-limits, rezzer-detect, rezzer-pipeline, rezzer-render, zipguard, serde, serde_json, sha2, unicode-normalization, thiserror |
| `src/lib.rs` | public API re-exports, `ConvertError` |
| `src/names.rs` | Crystalline slug, level names, sibling collision rule, reserved names |
| `src/state.rs` | `.rezzer/` folder, `RunFile`, `RunLock`, settings fingerprint |
| `src/journal.rs` | journal entries, append and sync, load with a torn last line, compaction, removals |
| `src/walk.rs` | `Walked`, `UnitItem`, `LevelItem`, `WalkLoss`, `ContainerReader` |
| `src/walk/folder.rs` | folder walk through `Folder` handles |
| `src/walk/zip.rs` | ZIP central directory walk and member payloads |
| `src/engine.rs` | `convert`: plan, diff, worker pool, journal, end-of-run steps |
| `src/overview.rs` | `LevelFacts` from journal entries; writes `_overview.md` and `_not-read*.md` |
| `src/nav.rs` | `overview`, `list`, `read` over a run |
| `src/progress.rs` | `Progress`, `ProgressCell`, `ProgressLine` throttle, ETA |
| `tests/*.rs` | one test file per module area (named in each task) |

Changed crates:

| File | Change |
|---|---|
| `crates/rezzer-pipeline/src/folder.rs` | `Folder` and `EntryKind` public; `Meta`, `WriteMode`, `Written`; `meta`, `self_meta`, `sub_os`, `write_atomic`, `rename_into`, `sync` |
| `crates/rezzer-pipeline/src/files.rs` | `write_new` through `write_atomic`; `same_but_generated`; `with_name_hash` |
| `crates/rezzer-pipeline/src/lib.rs` | `Opened`, `open_file`, `open_bytes`, `run_into`, `RunResult.written`, `WrittenFile` |
| `crates/rezzer-detect/src/lib.rs`, `src/source.rs` | `open_file` from an open handle |
| `crates/rezzer-render/src/lib.rs`, `src/frontmatter.rs` | `UnitMeta`, `Link`, `RenderOptions.unit`, unit keys, `member_of` relation, `source_date` public |
| `crates/rezzer-render/src/collection.rs` (new) | `LevelFacts`, `render_level_overview`, `render_not_read` |
| `crates/rezzer-limits/src/lib.rs` | container and walk limits |
| `crates/formats/zipguard/src/lib.rs` | `SeekArchive<R: Read + Seek>` with per-entry facts and lenient names |
| `crates/rezzer-cli/src/lib.rs`, `src/convert.rs` (new), `src/nav.rs` (new) | `convert`, `overview`, `list`, two-argument `read` |
| `crates/rezzer-mcp/src/lib.rs`, `src/tools.rs`, `src/jobs.rs` (new), `src/nav_tools.rs` (new) | job start from `rez`, `job`, `overview`, `list`, `read` |
| `Cargo.toml` | workspace member `crates/rezzer-collection` |

---

# Part A: folder conversion as a library

### Task 1: Folder handle made public, atomic writes, write-if-changed

**Files:**
- Modify: `crates/rezzer-pipeline/src/folder.rs`
- Modify: `crates/rezzer-pipeline/src/files.rs:893-910` (`write_new`)
- Modify: `crates/rezzer-pipeline/src/lib.rs` (re-exports)
- Test: `crates/rezzer-pipeline/tests/folder.rs` (new), `crates/rezzer-pipeline/tests/pipeline.rs`

**Interfaces:**
- Produces (all re-exported from `rezzer_pipeline`):
  - `pub struct Folder` (was `pub(crate)`). Public methods: `open(&Path) -> io::Result<Option<Folder>>`, `create(&Path) -> io::Result<Folder>`, `path(&self) -> &Path`, `sub(&self, &str, create: bool) -> io::Result<Folder>`, `kind(&self, &OsStr) -> io::Result<Option<EntryKind>>`, `open_file(&self, &OsStr) -> io::Result<Option<File>>`, `entries(&self) -> io::Result<Vec<(OsString, EntryKind)>>`, `remove_file(&self, &OsStr) -> io::Result<()>`, `remove_dir(&self, &str) -> io::Result<()>`
  - `pub enum EntryKind { File, Dir, Other }`
  - `pub struct Meta { pub kind: EntryKind, pub size: u64, pub modified_ns: i128, pub dev: u64, pub ino: u64 }`
  - `Folder::meta(&self, name: &OsStr) -> io::Result<Option<Meta>>` (no follow)
  - `Folder::self_meta(&self) -> io::Result<Meta>` (fstat of the handle)
  - `Folder::sub_os(&self, name: &OsStr) -> io::Result<Folder>` (read-only open of a non-UTF-8 name, no create, no follow)
  - `pub enum WriteMode { New, Replace, ReplaceIfChanged }`, `pub enum Written { Created, Replaced, Unchanged }`
  - `Folder::write_atomic(&self, name: &str, bytes: &[u8], mode: WriteMode, tmp: Option<&Folder>) -> io::Result<Written>`
  - `Folder::rename_into(&self, name: &OsStr, to: &Folder, to_name: &str) -> io::Result<()>` (no replace of an existing target)
  - `Folder::sync(&self) -> io::Result<()>`
  - `pub fn same_but_generated(old: &[u8], new: &[u8]) -> bool`
  - `pub fn is_plain_component(name: &OsStr) -> bool` (the existing private `plain` plus `one_normal` rule, made public so Task 12 uses the same rule)
  - `pub fn with_name_hash(leaf: &str, original: &str) -> String` (`<leaf>-<first 8 hex of SHA-256 of NFC original>`, the rule `main_name` already uses)

- [ ] **Step 1: Write the failing tests** in `crates/rezzer-pipeline/tests/folder.rs`

```rust
#[test]
fn write_atomic_new_never_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let f = Folder::create(dir.path()).unwrap();
    assert_eq!(f.write_atomic("a.md", b"one", WriteMode::New, None).unwrap(), Written::Created);
    assert!(f.write_atomic("a.md", b"two", WriteMode::New, None).is_err());
    assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), b"one");
    assert_no_temp_left(dir.path()); // no entry other than a.md
}

#[test]
fn replace_if_changed_ignores_only_the_generated_line() {
    let old = b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-01-01T00:00:00Z }\n---\n\nx\n";
    let same = b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-02-02T00:00:00Z }\n---\n\nx\n";
    let other = b"---\ntype: source\ngenerated: { by: rezzer/0.2.0, at: 2026-02-02T00:00:00Z }\n---\n\ny\n";
    // ... write old, then:
    assert_eq!(f.write_atomic("a.md", same, WriteMode::ReplaceIfChanged, None).unwrap(), Written::Unchanged);
    assert_eq!(read("a.md"), old);
    assert_eq!(f.write_atomic("a.md", other, WriteMode::ReplaceIfChanged, None).unwrap(), Written::Replaced);
}

#[test]
fn a_generated_line_in_the_body_is_compared() {
    // "generated: ..." after the closing --- is content, not the stamp
    assert!(!same_but_generated(b"---\na: 1\n---\ngenerated: 1\n", b"---\na: 1\n---\ngenerated: 2\n"));
}

#[test]
fn write_atomic_uses_the_tmp_folder_and_leaves_nothing_there() { /* tmp = Some(&sub ".t"); after write .t is empty */ }

#[cfg(unix)]
#[test]
fn rename_into_moves_across_folders_without_following_a_symlink() {
    // src/a.md moved to dst/b.md; a symlink named b.md in dst makes it fail and stays
}

#[cfg(unix)]
#[test]
fn new_falls_back_to_rename_where_hard_links_fail() {
    // a test-only switch makes the link step return ENOTSUP (also EPERM, EMLINK):
    // write_atomic New still gives Created; an existing a.md still makes it fail and stay
}

#[cfg(unix)]
#[test]
fn meta_does_not_follow_and_reports_size_and_mtime() {
    // a symlink gives kind Other; a 5-byte file gives size 5 and the mtime of std::fs::metadata in ns
}
```

Add to `crates/rezzer-pipeline/tests/pipeline.rs`:

```rust
#[test]
fn a_second_identical_run_with_output_dir_keeps_the_file_untouched() {
    // run_path twice with output_dir and generated_at 2026-01-01 then 2026-02-02:
    // the .md bytes equal the first run's bytes (old time kept), mtime unchanged
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-pipeline --test folder --test pipeline`
Expected: FAIL to compile ("`Folder` is private", "cannot find `write_atomic`").

- [ ] **Step 3: Implement in `folder.rs` and `files.rs`**

- `write_atomic` (Unix): create `.<name>.rezzer-<pid>-<counter>` in `tmp.unwrap_or(self)` with `O_CREAT|O_EXCL|O_NOFOLLOW`, write, `fsync`. For `New`: `linkat(tmp, self/name)` (fails on an existing entry), then `unlinkat(tmp)`. Where hard links are not possible (`ENOTSUP`, `EPERM` or `EMLINK`, for example exFAT, FAT or many SMB shares), fall back to a no-follow existence check, then `renameat`. That fallback has the same small race today's `create_new` accepts, and the module docs name it. For `Replace`: `renameat`. For `ReplaceIfChanged`: read the old file through `open_file`. If `same_but_generated` (for `.md`) or byte-equal (otherwise) says equal, remove the temp file and return `Unchanged`, else `renameat`. On any error the temp file is removed.
- Off Unix: the same steps by path with `std::fs`, as the module's Windows note already accepts.
- `same_but_generated`: equal after removing, from each side, the first line that starts with `generated: ` inside the leading `---` block. Without a leading block, compare bytes.
- `files::write_new(.., replace)` calls `write_atomic(name, bytes, if replace { ReplaceIfChanged } else { New }, None)`. The check before the write stays as it is.
- Update the module docs of `folder.rs` and `files.rs`: atomic writes, the write-if-changed rule, and that a second identical run keeps the old `generated.at` (Q6).

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-pipeline`
Expected: PASS, with no change to existing snapshots.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-pipeline
git commit -m "feat(pipeline): write output files atomically and keep unchanged ones"
```

### Task 2: Open by handle and run into a folder with unit metadata

**Files:**
- Modify: `crates/rezzer-detect/src/lib.rs`, `crates/rezzer-detect/src/source.rs:24-108`
- Modify: `crates/rezzer-pipeline/src/lib.rs` (`run_source` split so the write path takes a `&Folder`)
- Modify: `crates/rezzer-render/src/lib.rs:323-380` (`RenderOptions`), `crates/rezzer-render/src/frontmatter.rs` (`render`, the key block after the part keys), the main-document render path of `render_output`
- Test: `crates/rezzer-detect/tests/detect.rs`, `crates/rezzer-pipeline/tests/pipeline.rs`, `crates/rezzer-render/tests/render.rs`

**Interfaces:**
- Consumes: `Folder`, `Written`, `WriteMode` (Task 1).
- Produces:
  - `rezzer_detect::open_file(file: std::fs::File, path: &Path, limits: &Limits, detector: &Detector<'_>) -> Result<Source, OpenError>`. `open` becomes `open_file(open_file_by_path(path)?, ..)`.
  - `rezzer_render::UnitMeta { pub address: String, pub parent_address: String, pub leaf: String, pub resource: Option<String>, pub container: Option<String>, pub member_path: Option<String>, pub member_of: Option<Link> }`
  - `rezzer_render::Link { pub title: String, pub href: String }`
  - `RenderOptions.unit: Option<UnitMeta>` (default `None`)
  - `rezzer_render::source_date(doc: &Document) -> Option<(String, &'static str)>` (made public, same rule as the frontmatter)
  - `rezzer_pipeline::Opened` (holds the `Source` and the detection panic message); `Opened::source(&self) -> &Source`
  - `Pipeline::open_file(&self, file: File, path: &Path) -> Result<Opened, OpenError>`
  - `Pipeline::open_bytes(&self, name: &str, bytes: Vec<u8>) -> Result<Opened, OpenError>`
  - `Pipeline::run_into(&self, opened: Opened, req: &Request, out: &Folder, unit: Option<UnitMeta>) -> RunResult`
  - `RunResult.written: Vec<WrittenFile>`, `pub struct WrittenFile { pub path: String, pub sha256: String, pub written: Written }` (path relative to `out`, `/`-separated; every Markdown, JSON and asset file of this read)

- [ ] **Step 1: Write the failing tests**

```rust
// rezzer-detect/tests/detect.rs
#[test]
fn open_file_takes_type_and_size_from_the_handle() {
    // open a file, then replace the path with a 10 MB file: Source.size is the first file's
}

// rezzer-render/tests/render.rs
#[test]
fn unit_keys_follow_the_part_keys_and_member_of_closes_the_document() {
    let opts = RenderOptions { unit: Some(UnitMeta {
        address: "docs/specs/pump.pdf".into(), parent_address: "docs/specs".into(),
        leaf: "pump.pdf".into(), resource: Some("/src/a.zip#specs/pump.pdf".into()),
        container: Some("/src/a.zip".into()), member_path: Some("specs/pump.pdf".into()),
        member_of: Some(Link { title: "specs".into(), href: "_overview.md".into() }) }), ..base() };
    let md = render(&doc, Completeness::Complete, &opts);
    assert!(md.contains("resource: \"/src/a.zip#specs/pump.pdf\"\n"));
    assert_key_order(&md, &["losses", "address", "parent_address", "container", "container_member"]);
    assert!(md.ends_with("## Relations\n\n- member_of [specs](_overview.md)\n"));
}

#[test]
fn without_unit_the_output_is_unchanged() { /* existing snapshot set passes as is */ }

// rezzer-pipeline/tests/pipeline.rs
#[test]
fn run_into_writes_under_the_given_handle_with_the_leaf_as_name() {
    // out = Folder::create(tmp/a); unit.leaf = "report.pdf-1a2b3c4d" for source "Report.pdf":
    // writes report.pdf-1a2b3c4d.md; RunResult.written lists it with its sha256 and Written::Created
}

#[cfg(unix)]
#[test]
fn run_into_never_writes_through_a_swapped_folder() {
    // open out, then rename it away and put a symlink to elsewhere at its path: nothing lands elsewhere
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-detect -p rezzer-render -p rezzer-pipeline`
Expected: FAIL to compile (unknown `UnitMeta`, `run_into`, `open_file`).

- [ ] **Step 3: Implement**

- `run_source` keeps its behaviour for `run_path` and `run_bytes`. The part that opens the output folder by path becomes a call into a shared `write_into(&Folder, ..)`, which `run_into` calls with the handle it was given.
- With `unit.leaf` set, the main name is `unit.leaf` and the stem is `folder_stem(&unit.leaf)` instead of names from `src.name`.
- With `unit.resource` set, `resource` and the same-source check in `files::check_paths` use it.
- The frontmatter writes `address`, `parent_address`, then `container` and `container_member` when set, quoted, right after the part keys.
- The main document (not the parts) ends with `## Relations` and `- member_of [<title>](<href>)`, the title escaped as the parts escape titles.
- `written` is filled from what `write_files` and `write_assets` wrote, with the SHA-256 of the bytes written or kept.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-detect -p rezzer-render -p rezzer-pipeline`
Expected: PASS, with all existing snapshots unchanged.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-detect crates/rezzer-render crates/rezzer-pipeline
git commit -m "feat(pipeline): read an open file into an open folder with collection keys"
```

### Task 3: Crate `rezzer-collection` and collection names

**Files:**
- Create: `crates/rezzer-collection/Cargo.toml`, `src/lib.rs`, `src/names.rs`
- Modify: `Cargo.toml` (workspace member)
- Test: `crates/rezzer-collection/tests/names.rs`

**Interfaces:**
- Consumes: `rezzer_pipeline::{main_name, with_name_hash}`.
- Produces:
  - `pub fn crystalline_slug(leaf: &str) -> String`. A documented copy of Crystalline 0.35 `address::slugify` for one path segment: lowercase, each run of characters outside `[a-z0-9-]` becomes one `-`, trim `-`. Doc comment: "keep in step with Crystalline's slugify; the test pins its examples".
  - `pub fn level_name(source_name: &str) -> String`: `main_name` rules, plus the name hash when the name ends in `.md`, `.json`, `.assets` or `.parts` (any case), so a folder never lands on a unit's files.
  - `pub enum SiblingKind { Unit, Level }`, `pub struct Sibling { pub name: OsString, pub kind: SiblingKind }`
  - `pub const RESERVED_IN_LEVEL: &[&str] = &["overview", "not-read"]` (slugs; `not-read-<digits>` is matched too)
  - `pub const RESERVED_AT_OUTPUT_ROOT: &[&str] = &["mail", "attachment"]`
  - `pub fn plan_names(siblings: &[Sibling], reserved: &[&str]) -> Vec<String>`: the output leaf for each sibling, same order as the input. A name that is not UTF-8 is read lossily and always gets the name hash of its bytes.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn slug_matches_crystalline_examples() {
    assert_eq!(crystalline_slug("_overview"), "overview");
    assert_eq!(crystalline_slug("Report.pdf"), "report-pdf");
    assert_eq!(crystalline_slug("a b.pdf"), "a-b-pdf");
    assert_eq!(crystalline_slug("a_b.pdf"), "a-b-pdf");
    assert_eq!(crystalline_slug("Übersicht"), "bersicht");
}

#[test]
fn slug_collisions_hash_every_member() {
    let out = plan_names(&units(&["Report.pdf", "report.pdf", "other.txt"]), RESERVED_IN_LEVEL);
    assert_ne!(out[0], out[1]);
    assert!(out[0].starts_with("Report.pdf-") && out[1].starts_with("report.pdf-"));
    assert_eq!(out[2], "other.txt");
}

#[test]
fn nfc_and_nfd_forms_collide_and_get_hashed() { /* "Mu\u{308}ller.txt" and "Müller.txt" */ }

#[test]
fn walk_order_does_not_change_names() {
    // plan_names of a permutation gives each name the same leaf
}

#[test]
fn a_file_named_overview_never_takes_the_overview_permalink() {
    let out = plan_names(&units(&["overview", "Not Read"]), RESERVED_IN_LEVEL);
    assert!(out[0].starts_with("overview-") && out[1].starts_with("Not Read-"));
}

#[test]
fn an_empty_slug_name_gets_the_hash() {
    // Crystalline's slug drops non-ASCII: "日本語" has an empty slug and always gets the name hash
    let out = plan_names(&units(&["日本語", "a.txt"]), RESERVED_IN_LEVEL);
    assert!(out[0].starts_with("日本語-")); assert_eq!(out[1], "a.txt");
}

#[test]
fn a_run_folder_named_mail_is_hashed() {
    let out = plan_names(&levels(&["mail", "Attachment", "projects"]), RESERVED_AT_OUTPUT_ROOT);
    assert!(out[0].starts_with("mail-") && out[1].starts_with("Attachment-"));
    assert_eq!(out[2], "projects");
}

#[test]
fn a_level_ending_in_md_or_assets_is_hashed() {
    assert!(level_name("x.md").starts_with("x.md-"));
    assert!(level_name("report.pdf.assets").starts_with("report.pdf.assets-"));
    assert_eq!(level_name("specs"), "specs");
}

#[cfg(unix)]
#[test]
fn a_non_utf8_name_gets_a_hash_of_its_bytes() { /* two names differing in one invalid byte differ */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test names`
Expected: FAIL (crate missing).

- [ ] **Step 3: Implement `names.rs`** with the signatures above. Leaves of units come from `main_name`, leaves of levels from `level_name`. Groups are formed by `crystalline_slug(leaf)`. A group of two or more, a reserved slug or an empty slug gets `with_name_hash(leaf, original)`. If two hashed leaves still collide (a hash collision), the later one in byte order of the original name gets a second hash of `original + "\0"`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection --test names`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add Cargo.toml Cargo.lock crates/rezzer-collection
git commit -m "feat(collection): add the collection crate with permalink-safe names"
```

### Task 4: Run state, lock and journal

**Files:**
- Create: `crates/rezzer-collection/src/state.rs`, `src/journal.rs`
- Test: `crates/rezzer-collection/tests/journal.rs`, `tests/state.rs`

**Interfaces:**
- Consumes: `Folder`, `WriteMode` (Task 1); `Pipeline`, `Request`.
- Produces:
  - `pub const STATE_DIR: &str = ".rezzer"` with files `run.json`, `journal.jsonl`, `lock` and folders `tmp/`, `removed/`
  - `pub enum RunStatus { Running, Done, Stopped, Failed }` (serde snake_case)
  - `pub struct Summary { pub units: u64, pub read: u64, pub unchanged: u64, pub removed: u64, pub not_read: u64, pub partial: u64, pub failed: u64, pub seconds: u64 }`
  - `pub struct RunFile { pub v: u32, pub source: String, pub source_kind: SourceKind, pub source_sha256: Option<String>, pub settings: String, pub status: RunStatus, pub message: Option<String>, pub last: Option<Summary> }`, `pub enum SourceKind { Folder, Zip }`
  - `RunFile::load(state: &Folder) -> Result<Option<RunFile>, ConvertError>`, `RunFile::store(&self, state: &Folder) -> io::Result<()>` (atomic)
  - `pub struct RunLock`; `RunLock::acquire(state: &Folder) -> Result<RunLock, ConvertError>` (std `File::try_lock` on `lock`; released on drop and on process death)
  - `pub fn settings_fingerprint(req: &Request, limits: &Limits) -> String` (Q7)
  - `pub enum JournalKind { Unit, Level, NotRead }` (serde snake_case; not to be confused with `rezzer_pipeline::EntryKind`)
  - `pub struct Output { pub path: String, pub sha256: String }` (path relative to the output root, so mail outputs at `mail/<key>.md` fit)
  - `pub struct Entry { pub v: u32, pub kind: JournalKind, pub address: String, pub parent: String, pub source: String, pub size: u64, pub stamp: String, pub sha256: Option<String>, pub reader: Option<String>, pub settings: String, pub format: Option<String>, pub title: Option<String>, pub date: Option<String>, pub losses: u64, pub completeness: Option<String>, pub outputs: Vec<Output>, pub what: Option<String>, pub why: Option<String> }`. `stamp` is `f:<size>:<mtime ns>` for files and `z:<crc32>:<compressed>:<size>` for members.
  - `pub struct Journal`; `Journal::open(state: &Folder) -> io::Result<Journal>`, `append(&mut self, e: &Entry) -> io::Result<()>` (syncs per Q13), `finish(&mut self) -> io::Result<()>`
  - `pub struct Loaded { pub entries: BTreeMap<String, Entry>, pub torn: bool }`; `pub fn load(state: &Folder) -> io::Result<Loaded>` (last line per address wins; an unparsable last line is dropped and sets `torn`; an unparsable middle line is an error naming the line number)
  - `pub fn compact(state: &Folder, entries: &BTreeMap<String, Entry>) -> io::Result<()>` (sorted by address, atomic replace)
  - `pub fn removals(before: &BTreeMap<String, Entry>, after: &BTreeMap<String, Entry>) -> Vec<String>` (output paths no longer named by any entry in `after`)

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_torn_last_line_is_dropped_and_reported() {
    // write two full lines and half a third: load gives 2 entries, torn == true
}

#[test]
fn the_last_line_for_an_address_wins() { /* append a, b, a' -> entries[a] == a' */ }

#[test]
fn compaction_is_byte_stable() {
    // compact the same map twice from different append orders: identical journal bytes
}

#[test]
fn a_shared_output_is_removed_only_when_no_entry_names_it() {
    // before: u1 -> [attachment/ab.md], u2 -> [attachment/ab.md, mail/k1.md]; after: only u2
    assert!(removals(&before, &after).is_empty());
    // after: none -> both paths, sorted
}

#[test]
fn a_second_lock_is_refused() {
    let _first = RunLock::acquire(&state).unwrap();
    let err = RunLock::acquire(&state).unwrap_err();
    assert!(err.to_string().contains("another Rezzer run is using"));
}

#[test]
fn settings_fingerprint_moves_with_part_size_and_not_with_build() {
    assert_ne!(fp(Request { part_size: Some(5000), ..d() }), fp(d()));
    // BUILD_ID is not an input: the function takes no build id, pinned by a doc test
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test journal --test state`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `state.rs` and `journal.rs`.** One JSON object per line with `serde_json::to_string` (keys in struct order) and `"v": 1`. Optional fields are skipped when `None`. The journal holds no time stamp. Append uses `O_APPEND`. `ConvertError` gets `Locked { run: PathBuf }` with the message "another Rezzer run is using <run>; wait for it or stop it".

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): add the run file, run lock and journal"
```

### Task 5: Folder walk and the container limits

**Files:**
- Create: `crates/rezzer-collection/src/walk.rs`, `src/walk/folder.rs`
- Modify: `crates/rezzer-limits/src/lib.rs` (new `Limits` fields)
- Test: `crates/rezzer-collection/tests/walk.rs`, `crates/rezzer-limits/tests/limits.rs`

**Interfaces:**
- Consumes: `Folder`, `Meta` (Task 1); `plan_names`, `level_name` (Task 3).
- Produces:
  - New `Limits` fields, each with its reason in a doc comment:
    - `max_container_bytes: u64 = 1 TiB` (spec section 9)
    - `max_container_entries: u64 = 1_000_000`. Reason: the walk list and the central directory are held in memory at about 200 bytes per entry, so 200 MB at the limit. That is ten times the 100,000-file target. Also bounds a folder walk.
    - `max_walk_depth: u32 = 64`. Reason: each level holds one open folder handle while it is walked, and output paths stay far below PATH_MAX. Real trees seldom pass 20.
    - `max_container_depth: u32 = 3` (a ZIP inside a ZIP inside a ZIP). Reason: each nested archive is held in memory.
    - `max_nested_container_bytes: u64 = 512 MiB`. Reason: with depth 3 that holds at most 1.5 GiB on the one walker thread, under the 2 GB orientation.
  - `pub struct UnitItem { pub address: String, pub parent: String, pub leaf: String, pub source_rel: String, pub size: u64, pub stamp: String, pub at: At }`
  - `pub enum At { File { dirs: Vec<OsString>, name: OsString }, Member { archive: usize, index: usize } }`
  - `pub struct LevelItem { pub address: String, pub parent: String, pub title: String, pub source_rel: String }`
  - `pub struct WalkLoss { pub address: String, pub parent: String, pub source_rel: String, pub what: String, pub why: String }`
  - `pub struct Walked { pub units: Vec<UnitItem>, pub levels: Vec<LevelItem>, pub losses: Vec<WalkLoss>, pub complete: bool }` (units and levels sorted by address bytes)
  - `pub struct WalkOptions { pub include_hidden: bool, pub skip: Option<(u64, u64)> /* dev, ino of the output folder */ }`
  - `pub fn walk_folder(root: &Folder, run_address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked>`
  - `pub trait ContainerReader { fn id(&self) -> &'static str; fn walk(&self, run_address: &str, limits: &Limits, opts: &WalkOptions) -> io::Result<Walked>; }` (Q9; Task 9b and the mail plan implement it)

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn walk_lists_files_by_path_with_levels_and_stamps() {
    // tree: a.txt, sub/b.txt, sub/deep/c.txt -> units addresses run/a.txt, run/sub/b.txt, run/sub/deep/c.txt
    // levels run/sub, run/sub/deep; parent of b.txt is run/sub; stamp "f:<len>:<mtime ns>"
}

#[cfg(unix)]
#[test]
fn symlinks_fifos_and_sockets_are_not_read_and_not_followed() {
    // link -> /etc, fifo: two WalkLoss with why "symbolic link, not followed" / "not a regular file"
    // the walk does not block on the fifo
}

#[test]
fn hidden_entries_are_one_line_each_and_not_descended() {
    // .git/ with 50 files and .DS_Store -> 2 losses, 0 units from .git; include_hidden walks them
}

#[test]
fn output_inside_source_is_skipped() {
    // source/out is the output folder (skip = its dev, ino): no unit or loss under run/out
}

#[test]
fn walk_depth_limit_cuts_with_a_loss() {
    // depth limit 2, tree 4 deep: units to depth 2, one WalkLoss "folder deeper than 2 levels" per cut folder
    // depth limit 4: all units, no loss
}

#[test]
fn entry_limit_stops_the_walk_honestly() {
    // limit 3, 5 files: 3 units, complete == false, one loss naming "2 more entries not walked" (count exact)
    // limit 5: 5 units, complete == true
}

#[test]
fn a_folder_that_cannot_be_opened_is_a_loss() { /* chmod 000 sub: loss with the io error, rest walked */ }
```

In `crates/rezzer-limits/tests/limits.rs`: defaults pinned, a config TOML that sets each new field parses, and an unknown field is still refused.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test walk && cargo nextest run -p rezzer-limits`
Expected: FAIL.

- [ ] **Step 3: Implement `walk_folder`** as a depth-first walk over `Folder::entries`. Entries are sorted by name bytes, so the walk is the same on every file system. Folders are opened with `sub_os` (no follow), and each handle is dropped once its folder is listed. Names per level come from `plan_names`. A level's address is its parent's address plus its leaf, and the same holds for a unit's address. `source_rel` is the source-relative path, `/`-joined, lossy for display. A folder that cannot be read gives a loss, never an abort. Only the root failing to open is an error.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection -p rezzer-limits`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection crates/rezzer-limits
git commit -m "feat(collection): walk a folder without following links, with named limits"
```

### Task 6: Convert engine for folders (worker pool, journal, resume)

**Files:**
- Create: `crates/rezzer-collection/src/engine.rs`
- Test: `crates/rezzer-collection/tests/engine.rs`, `tests/common/mod.rs` (counting reader)

**Interfaces:**
- Consumes: Tasks 1 to 5; `Pipeline::{open_file, run_into}`, `UnitMeta`.
- Produces:
  - `pub struct ConvertOptions { pub source: PathBuf, pub output: PathBuf, pub request: Request, pub workers: usize, pub include_hidden: bool, pub progress: Arc<ProgressCell>, #[doc(hidden)] pub hooks: TestHooks }`. `request.cancel` stops the run, and `request.output_dir` is ignored. `ProgressCell` is defined here as a minimal `Mutex<Progress>` and filled out in Task 10.
  - `#[doc(hidden)] #[derive(Clone, Default)] pub struct TestHooks { pub before_read: Option<Arc<dyn Fn(&str) + Send + Sync>>, pub member_in_memory_max: Option<u64> }` (`before_read` gets the unit address right before its file is opened; `member_in_memory_max` is used by Task 9b)
  - `pub struct RunReport { pub run_dir: PathBuf, pub address: String, pub summary: Summary, pub status: RunStatus }`
  - `pub fn convert(pipeline: &Pipeline, opts: &ConvertOptions) -> Result<RunReport, ConvertError>`
  - `ConvertError` variants: `Source(String)` (cannot open the source), `NotAContainer(PathBuf)` (Q11), `OutputName(String)` (Q14), `OtherSource { run: PathBuf, theirs: String }`, `Locked { run }`, `Write(String)`
  - `pub fn default_workers() -> usize` (`available_parallelism - 1`, at least 1)

- [ ] **Step 1: Write the failing tests** (`tests/common/mod.rs` registers a counting text reader: `struct Counting(Arc<AtomicUsize>)` implementing `rezzer_model::Reader` for `FormatId::Text`, incremented in `read`)

```rust
#[test]
fn a_folder_becomes_one_unit_file_per_source_file() {
    let r = convert(&p, &opts(src, out)).unwrap();
    assert_eq!(r.summary.units, 3); assert_eq!(r.summary.read, 3);
    assert!(out.join("src/a.txt.md").is_file());
    let md = read(out.join("src/sub/b.txt.md"));
    assert!(md.contains("address: \"src/sub/b.txt\"\nparent_address: \"src/sub\"\n"));
    assert!(md.contains("- member_of [sub](_overview.md)"));
}

#[test]
fn resume_reads_only_what_the_journal_lacks() {
    // workers 1; hooks.before_read cancels request.cancel at the third unit; status Stopped
    // run again: run1.read + run2.read == 5, run2.unchanged == run1.read, counter == 5 in total,
    // and the journal names each address exactly once after compaction
}

#[test]
fn a_torn_journal_line_converts_that_unit_again_without_changing_bytes() {
    // after a full run, cut the journal's last line in half; run again: read == 1, file bytes equal
}

#[test]
fn a_file_swapped_for_a_symlink_after_the_walk_is_not_read() {
    // hooks.before_read replaces sub/b.txt with a symlink: not_read == 1 with
    // why "changed while Rezzer was reading: now a symbolic link"; the other units are converted
}

#[cfg(unix)]
#[test]
fn a_write_error_stops_cleanly_and_resume_finishes() {
    // make out/src/sub read-only: status Stopped with the io error in RunFile.message,
    // no temp file left in .rezzer/tmp; restore permissions, run again: read == the units of sub only
}

#[test]
fn another_source_with_the_same_name_is_refused() {
    // convert a/docs then b/docs into one output: OtherSource naming both paths; nothing written
}

#[test]
fn an_output_folder_named_mail_is_refused() { /* output .../Mail -> OutputName */ }

#[test]
fn a_plain_file_is_not_a_container() { /* source a.txt -> NotAContainer with the hint */ }

#[test]
fn workers_do_not_change_the_output() {
    // workers 1 and workers 4 into two outputs with generated_at fixed: trees byte-identical
    // (except .rezzer/run.json)
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test engine`
Expected: FAIL.

- [ ] **Step 3: Implement `convert`**

Order of steps:
1. Canonicalize the source.
2. Check the output folder's own name (Q14).
3. Open or create the output root `Folder`.
4. Plan the run leaf with `RESERVED_AT_OUTPUT_ROOT`.
5. `sub(run_leaf, true)`, then `sub(".rezzer", true)` and `RunLock::acquire`.
6. Load `RunFile`. Another source gives `OtherSource`. Store it with status `Running`, clear `.rezzer/tmp/` and load the journal.
7. Walk.
8. A unit whose entry matches stamp, reader and settings counts as `unchanged`. Its outputs are not opened.
9. Feed the rest to `workers` threads (`std::thread::scope`, two `std::sync::mpsc` channels, queue bound = workers).
10. Each worker re-opens its unit's folders from the run root and the output root by leaf (so it holds two folder handles at a time). It opens the file with `open_file` and checks that the handle's `Meta` still matches the walk stamp; otherwise the unit is not read. Then it calls `run_into` with `UnitMeta` (`member_of` = the parent level's title and `_overview.md`) and `tmp` = `.rezzer/tmp`.
11. Right after the walk, the main thread appends one `Level` entry per `LevelItem` (empty outputs), so navigation of a stopped or running run shows its subfolders. Then it appends one journal `Entry` per finished unit (outputs from `RunResult.written`) and one per `WalkLoss` (`kind: not_read`). It also updates the progress counters.
12. On cancel it drains the workers, then stores status `Stopped`. On a write error it stops feeding, drains, and stores status `Stopped` with the message.
13. Removals and overviews come in Tasks 7 and 8. Here the run ends with `journal::compact` and status `Done`.

A unit whose read failed or that panicked is still journalled (completeness `failed`), so a re-run does not retry it unless its stamp changes.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): convert a folder on a worker pool with resume"
```

### Task 7: Re-run (changed, new, removed) and idempotency

**Files:**
- Modify: `crates/rezzer-collection/src/engine.rs`
- Test: `crates/rezzer-collection/tests/rerun.rs`

**Interfaces:**
- Consumes: `journal::removals`, `Folder::rename_into` (Task 1).
- Produces: in `convert`, removed outputs are moved to `<run>/.rezzer/removed/<output path>` with folders made as needed. An existing name there gets ` (<n>)` before its extension, and nothing is ever deleted. `Summary.removed` counts units.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn rerun_with_nothing_changed_changes_no_byte() {
    // run 1 with generated_at 2026-01-01T00:00:00Z, snapshot every file's bytes and mtime except
    // .rezzer/run.json; run 2 with generated_at 2026-02-02T00:00:00Z: summary.read == 0,
    // unchanged == 3; every byte and mtime equal (overviews too), journal.jsonl bytes equal;
    // counter of the counting reader unchanged
}

#[test]
fn same_input_gives_same_output_bytes() {
    // generated_at fixed; convert into out1 and out2: trees equal except .rezzer/run.json
}

#[test]
fn a_changed_file_is_the_only_one_read_again() {
    // rewrite sub/b.txt with new text: read == 1, unchanged == 2; a.txt.md mtime unchanged
}

#[test]
fn a_touched_file_with_the_same_bytes_keeps_its_output_unless_a_fact_changed() {
    // set the mtime of a.txt one day later: read == 1; a.txt.md changes only in file_modified and
    // source_date lines (the frontmatter states mtime), and no other unit file is written
}

#[test]
fn a_new_file_is_added_without_renaming_others() { /* read == 1, unchanged == 3, old addresses stay */ }

#[test]
fn a_removed_file_moves_its_outputs_to_removed() {
    // delete sub/b.txt: removed == 1; out/src/sub/b.txt.md gone; .rezzer/removed/src/sub/b.txt.md present
    // and the journal no longer names it
}

#[test]
fn a_removal_never_moves_a_path_outside_the_run_folder() {
    // hand-made journal entry of this run naming mail/k1.md, then the unit disappears:
    // removed counts it, but out/mail/k1.md stays in place (Q16)
}

#[test]
fn a_stopped_walk_removes_nothing() { /* entry limit hit (complete == false): removed == 0 */ }

#[test]
fn a_changed_setting_converts_everything_again() { /* part_size 0 then 5000: read == 3 */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test rerun`
Expected: FAIL on the removal and idempotency assertions.

- [ ] **Step 3: Implement.** Removal runs only when the walk was complete and the run was not cancelled. Old entries whose address is absent from this walk are dropped from the map. `removals(before, after)` names the paths to move. Moves go output root to `.rezzer/removed/` through `rename_into`. Then compact.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): re-run only changed units and keep removed ones aside"
```

### Task 8: Overviews and not-read pages

**Files:**
- Create: `crates/rezzer-render/src/collection.rs`, `crates/rezzer-collection/src/overview.rs`
- Modify: `crates/rezzer-render/src/lib.rs` (re-exports), `crates/rezzer-collection/src/engine.rs` (end of run)
- Test: `crates/rezzer-render/tests/collection.rs`, `crates/rezzer-collection/tests/overview.rs`

**Interfaces:**
- Consumes: journal `Entry` (Task 4).
- Produces:
  - `rezzer_render::ChildRef { pub name: String, pub href: String, pub kind: &'static str /* "unit" | "level" */, pub size: u64, pub date: Option<String>, pub losses: u64 }`
  - `rezzer_render::LevelFacts { pub address: String, pub title: String, pub resource: String, pub units: u64, pub levels: u64, pub total_size: u64, pub losses: u64, pub not_read: u64, pub not_read_href: Option<String>, pub by_format: Vec<(String, u64)>, pub first_date: Option<String>, pub last_date: Option<String>, pub largest: Vec<ChildRef>, pub newest: Option<ChildRef>, pub oldest: Option<ChildRef>, pub children: Vec<ChildRef>, pub children_total: u64, pub pages: u64 }`
  - `rezzer_render::render_level_overview(facts: &LevelFacts, generated_at: &str, rezzer_version: &str) -> String`
  - `rezzer_render::NotReadLine { pub address: String, pub source: String, pub what: String, pub why: String }`
  - `rezzer_render::render_not_read(lines: &[NotReadLine], page: usize, pages: usize, run_title: &str, generated_at: &str, rezzer_version: &str) -> String`
  - `rezzer_collection::overview::facts(entries: &BTreeMap<String, Entry>, level: &str, page_items: usize) -> LevelFacts` (counts over the whole subtree; `children` is the first page of direct children)
  - `pub const PAGE_ITEMS: usize = 100` (spec section 7) and `pub const LIST_CAP: usize = 20` (spec section 6)
  - `pub fn write_overviews(out_root: &Folder, run_leaf: &str, entries: &BTreeMap<String, Entry>, part_size: usize, generated_at: &str) -> io::Result<Vec<Output>>`

- [ ] **Step 1: Write the failing tests**

```rust
// rezzer-render/tests/collection.rs
#[test]
fn overview_frontmatter_is_okf_then_rezzer_keys() {
    let md = render_level_overview(&facts(), "2026-01-01T00:00:00Z", "0.2.0");
    assert!(md.starts_with("---\ntype: source\ntitle: \"Overview of specs\"\ndescription: "));
    assert_key_order(&md, &["type","title","description","resource","tags","generated","status","address","units","levels","losses","not_read"]);
    assert!(!md.contains("permalink:"));
}

#[test]
fn lists_are_capped_at_20_with_a_count() {
    // 25 formats -> 20 rows and the line "and 5 more"
}

#[test]
fn every_count_links_to_where_it_is_checked() {
    // the not-read count is a link to ../_not-read.md (relative); each child row links its file
}

#[test]
fn overview_is_not_prose() {
    // every body line is a heading, a table row, a list item of counted facts, or a link line;
    // no sentence ending in "." outside the fixed one-line labels listed in collection.rs
}

// rezzer-collection/tests/overview.rs
#[test]
fn overviews_are_written_for_every_level_and_stay_byte_stable() {
    // after convert: src/_overview.md and src/sub/_overview.md exist; a re-run keeps both files untouched
}

#[test]
fn not_read_pages_split_at_the_part_size() {
    // 3,000 not-read lines with part_size 2500: _not-read.md, _not-read-2.md ... each under 2500 tokens
    // (count with rezzer_render's token estimate), linked in order, every line present exactly once
}

#[test]
fn a_worst_case_overview_fits_the_part_size() {
    // 100 children with 120-byte names, 25 formats, every capped list full: the rendered overview
    // is under 10,000 tokens by rezzer_render's estimate (Q15)
}

#[test]
fn a_counted_fact_matches_the_journal() {
    // units, total_size, by_format, first and last date equal sums over the journal entries
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-render --test collection && cargo nextest run -p rezzer-collection --test overview`
Expected: FAIL.

- [ ] **Step 3: Implement.** The overview body sections are fixed: `# Overview of <title>`, `## Counts` (table), `## Formats` (table, capped), `## Time range`, `## Largest` (capped), `## Newest and oldest`, `## Contents` (first page of children, then "Page 1 of N; rezzer list <address> --page 2"), `## Not read` (count and link). Order: counts descending, then name bytes. Overviews and not-read pages are written with `WriteMode::ReplaceIfChanged`, and the `Level` entries the walk journalled are rewritten with these files as their `Output`s. `_not-read.md` sits at the run root. Its pages are cut by `rezzer_render::paginate` with the part size, and every page links the next one. The engine calls `write_overviews` after the removal step and before compaction.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-render -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-render crates/rezzer-collection
git commit -m "feat(collection): write counted overviews and not-read pages per level"
```

---

# Part B: ZIP, progress, CLI, navigation, MCP

### Task 9a: `zipguard::SeekArchive` for archives on disk

**Files:**
- Modify: `crates/formats/zipguard/src/lib.rs` (add `SeekArchive`; `Archive` stays as it is)
- Test: `crates/formats/zipguard/tests/zipguard.rs`

**Interfaces:**
- Produces:
  - `pub struct EntryInfo { pub name: String, pub parts: Result<Vec<String>, &'static str>, pub is_dir: bool, pub is_symlink: bool, pub encrypted: bool, pub size: u64, pub compressed: u64, pub crc32: u32 }`. `parts` is `Err(why)` for a NUL, an absolute path, a drive letter or `..`.
  - `pub struct SeekArchive<R: Read + Seek>`; `SeekArchive::open(reader: R, max_entries: usize) -> Result<SeekArchive<R>, ZipError>`. A duplicate path, a local header that disagrees with the central directory, or overlapping entries still fail the whole archive, because it could be read two ways. An unsafe name does not fail it; it is reported per entry.
  - `SeekArchive::entries(&self) -> &[EntryInfo]`
  - `SeekArchive::copy_to(&mut self, index: usize, out: &mut dyn Write, caps: Caps) -> Result<u64, ZipError>`; `pub struct Caps { pub max_entry_bytes: u64, pub max_ratio: u64, pub remaining_total: u64 }`. Real unpacked bytes are counted, as `Archive::pump` does.

- [ ] **Step 1: Write the failing tests** (archives built in the test with `zip::ZipWriter`)

```rust
#[test]
fn unsafe_names_are_reported_per_entry() {
    // ../evil.txt, /etc/x, C:\x, "a\0b", ok.txt over a File: open succeeds;
    // entries()[0..4].parts are Err with "climbs out with ..", "is an absolute path" x2, "contains a NUL byte"
}

#[test]
fn a_symlink_entry_is_marked() { /* unix mode 0o120777 -> is_symlink */ }

#[test]
fn duplicate_names_fail_the_archive() { /* a.txt twice -> ZipError::Damaged */ }

#[test]
fn ratio_and_entry_caps_count_real_bytes() {
    // 1 GiB of zeros deflated: copy_to with max_ratio 100 -> Limit "compression ratio"; with 2000 -> Ok
    // a member whose header understates its size -> Limit "larger than its declared size"
}

#[test]
fn entry_count_over_the_limit_fails_open() { /* 5 entries, max 3 -> Limit; max 5 -> Ok */ }

#[test]
fn entry_facts_need_no_decompression() { /* crc32, size and compressed read from the directory equal the writer's */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p zipguard`
Expected: FAIL to compile.

- [ ] **Step 3: Implement.** `SeekArchive` shares the name and consistency checks with `Archive` through private functions (`unsafe_name`, `path_of`). Entry facts come from `by_index_raw` (no decompression). `copy_to` uses the same three-cap loop as `pump`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p zipguard -p rezzer-read-sheet`
Expected: PASS (the sheet reader still uses `Archive` unchanged).

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/formats/zipguard
git commit -m "feat(zipguard): read archives on disk with per-entry facts"
```

### Task 9b: ZIP container in the collection (hostile input)

**Files:**
- Create: `crates/rezzer-collection/src/walk/zip.rs`
- Modify: `crates/rezzer-collection/src/engine.rs` (a unit detected as `FormatId::Zip` becomes a level; members are fed by the one walker thread)
- Test: `crates/rezzer-collection/tests/zip.rs`, `tests/common/mod.rs` (copy `zip_of` from `crates/rezzer/tests/hostile.rs`)

**Interfaces:**
- Consumes: `SeekArchive`, `EntryInfo`, `Caps` (Task 9a); container limits (Task 5); `TestHooks.member_in_memory_max` (Task 6).
- Produces:
  - `pub struct ZipContainer<R>`, implementing `ContainerReader`. Addresses are `<level address>/<planned leaf per path part>`, and stamps are `z:<crc32>:<compressed>:<size>`.
  - `pub const MEMBER_IN_MEMORY_MAX: u64 = 64 * 1024 * 1024`. Reason: the same cut as `rezzer-detect`'s in-memory read. A larger member is unpacked to `.rezzer/tmp/` and opened as a file, so memory stays at (workers + queue) times this cut.
  - The total unpacked bytes of one container are capped at `min(max_container_bytes, max_ratio * container size)`. Reason: no entry may pass the ratio, so their sum cannot honestly pass it either.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_zip_becomes_a_level_with_one_unit_per_member() {
    // folder with docs.zip {a.txt, specs/b.txt}: units src/docs.zip/a.txt and src/docs.zip/specs/b.txt,
    // resource "<canonical zip path>#specs/b.txt", container_member "specs/b.txt", no docs.zip.md
}

#[test]
fn traversal_absolute_drive_and_nul_names_are_losses_not_files() {
    // entries ../evil.txt, /etc/x, C:\x, "a\0b", ok.txt -> 4 not-read lines with their reasons, 1 unit,
    // nothing written outside the run folder (walk the whole tempdir to check)
}

#[test]
fn a_symlink_entry_is_not_followed() { /* loss "symbolic link, not followed", nothing written for it */ }

#[test]
fn duplicate_names_make_the_zip_one_not_read_line() { /* the rest of the folder is converted */ }

#[test]
fn ratio_bomb_member_is_a_loss_and_the_rest_is_read() { /* 1 loss naming the ratio limit, 1 unit */ }

#[test]
fn total_unpacked_cap_stops_further_members() {
    // three members each under the ratio; cap set to fit two: 2 units, 1 loss naming the total limit
}

#[test]
fn nested_zip_depth_is_bounded() {
    // zip in zip in zip in zip: with max_container_depth 3, the innermost is a loss; with 4 it is a level
}

#[test]
fn nested_zip_over_the_nested_size_limit_is_a_loss() { /* max_nested_container_bytes moved both ways */ }

#[test]
fn an_unchanged_member_is_not_read_on_rerun() {
    // counting reader: second run reads 0 members; rewrite the zip with one member changed -> 1
}

#[test]
fn a_large_member_goes_through_a_temp_file_and_leaves_none() { /* hooks.member_in_memory_max = Some(16) */ }

#[test]
fn a_top_level_zip_source_is_one_run() {
    // convert docs.zip -o out: run folder out/docs.zip with _overview.md; RunFile.source_sha256 set
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test zip`
Expected: FAIL.

- [ ] **Step 3: Implement.** The engine:
- On a top-level ZIP source, opens the file and hashes it once for `run.json`.
- Walks it with `ZipContainer` over the open `File`.
- Feeds members from one walker thread: memory payloads go through `Pipeline::open_bytes`, and spilled ones through `open_file` of the temp file.
- When a folder unit or a member is detected as `FormatId::Zip`, journals it as a `Level` entry with its stamp and walks it as a nested container. An unchanged level stamp skips the whole subtree without opening it.

Encrypted members are losses ("encrypted, no password given").

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): read ZIP archives as containers within named limits"
```

### Task 10: Progress model, throttle and ETA

**Files:**
- Create or complete: `crates/rezzer-collection/src/progress.rs`
- Modify: `crates/rezzer-collection/src/engine.rs` (phases and counters)
- Test: `crates/rezzer-collection/tests/progress.rs`

**Interfaces:**
- Produces:
  - `pub enum ProgressUnit { Items, Bytes, Pages }`
  - `pub struct Progress { pub phase: String, pub done: u64, pub total: Option<u64>, pub unit: ProgressUnit, pub read: u64, pub unchanged: u64, pub not_read: u64, pub eta_seconds: Option<u64> }` (spec section 10)
  - `pub struct ProgressCell` with `new() -> ProgressCell`, `update(&self, f: impl FnOnce(&mut Progress))`, `snapshot(&self) -> Progress`, `finished(&self) -> bool`
  - `pub fn eta(done: u64, total: u64, elapsed: Duration) -> Option<u64>` (only once `done * 20 >= total` and `elapsed >= 30 s`)
  - `pub struct ProgressLine { terminal: bool, last: Option<Duration> }`; `ProgressLine::new(terminal: bool) -> ProgressLine`; `offer(&mut self, now: Duration, p: &Progress) -> Option<String>` (a line at most every 250 ms on a terminal, every 10 s otherwise); `final_line(&self, s: &Summary) -> String`

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn terminal_lines_come_at_most_four_times_a_second() {
    let mut l = ProgressLine::new(true);
    let shown = (0..20).filter(|i| l.offer(Duration::from_millis(i * 100), &p()).is_some()).count();
    assert_eq!(shown, 7); // at 0, 300, 600, ... 1800 ms (an offer at 250 ms or later after the last)
}

#[test]
fn plain_lines_come_every_ten_seconds() { /* offers each second for 35 s: 4 lines (0, 10, 20, 30) */ }

#[test]
fn eta_waits_for_five_percent_and_thirty_seconds() {
    assert_eq!(eta(4, 100, Duration::from_secs(60)), None);
    assert_eq!(eta(5, 100, Duration::from_secs(29)), None);
    assert_eq!(eta(5, 100, Duration::from_secs(30)), Some(570));
}

#[test]
fn engine_phases_and_counts_add_up() {
    // a convert with 5 units, 2 unchanged: final snapshot done == total == 5, read 3, unchanged 2;
    // phases seen in order: "walking", "reading", "writing overviews"
}

#[test]
fn the_line_names_counts_and_phase_in_plain_words() {
    // "reading: 3 of 5 items, 2 unchanged, 0 not read, about 2 min left" (no em or en dash)
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test progress`
Expected: FAIL.

- [ ] **Step 3: Implement** with the signatures above. The engine updates the cell at loop boundaries only: per unit finished, per level walked, per overview written.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): add the progress model with a throttled line and ETA"
```

### Task 11: CLI `rezzer convert`

**Files:**
- Create: `crates/rezzer-cli/src/convert.rs`
- Modify: `crates/rezzer-cli/src/lib.rs` (`Command::Convert`), `crates/rezzer-cli/Cargo.toml` (dep `rezzer-collection`; tokio features `rt-multi-thread`, `signal`)
- Test: `crates/rezzer/tests/convert.rs` (new)

**Interfaces:**
- Consumes: `convert`, `ConvertOptions`, `ProgressCell`, `ProgressLine` (Tasks 6 and 10).
- Produces: `rezzer convert <SOURCE> -o <DIR> [--jobs N] [--quiet] [--include-hidden] [--part-size TOKENS] [--table-style ..] [--notes ..]`.
  - Exit 0: every unit complete and nothing not read.
  - Exit 2: any unit partial or failed, or any not-read line.
  - Exit 1: the run failed, was stopped, or a usage error.
  - stdout gets one summary line at the end; the progress line goes to stderr.

- [ ] **Step 1: Write the failing tests** (assert_cmd over the built binary; fixture folders made in a tempdir)

```rust
#[test]
fn convert_writes_the_collection_and_a_summary() {
    // rezzer convert src -o out --quiet: exit 0; out/src/_overview.md exists;
    // stdout: "converted src: 3 read, 0 unchanged, 0 removed, 0 not read" ; stderr empty with --quiet
}

#[test]
fn not_read_lines_give_exit_two() { /* a fifo or a symlink in src -> exit 2 */ }

#[test]
fn progress_on_a_pipe_is_plain_lines() {
    // stderr not a terminal: no carriage return in stderr; the final line is present
}

#[cfg(unix)]
#[test]
fn a_killed_run_resumes_where_it_stopped() {
    // 200 small files; spawn convert --jobs 1; poll .rezzer/journal.jsonl until it has >= 20 lines,
    // then SIGKILL the child (std::process::Child::kill) and wait for it; count the complete unit
    // lines L in the journal now; run again: exit 0, unchanged == L, read + unchanged == 200,
    // and every unit file parses
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_cleanly_with_exit_one() {
    // 200 files, --jobs 1; after >= 20 journal lines send SIGINT to the child (see note):
    // exit 1, stderr names "stopped; run the same command again to resume", run.json status stopped,
    // .rezzer/tmp empty
}

#[test]
fn two_converts_on_one_output_refuse_the_second() {
    // hold the lock from a test-side RunLock; rezzer convert exits 1 with "another Rezzer run is using"
}

#[test]
fn convert_of_a_plain_file_points_to_read() { /* exit 1, message from Q11 */ }
```

Note for `ctrl_c_stops_cleanly_with_exit_one`: no external program may be run, so the test sends SIGINT through `rustix::process::kill_process` (rustix is already a workspace dependency; add the `process` feature in the `rezzer` crate's dev-dependencies only). If the controller does not want that feature, the test becomes a unit test of the handler's effect: the cancel token set, then status `Stopped`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer --test convert`
Expected: FAIL ("unrecognized subcommand 'convert'").

- [ ] **Step 3: Implement.**
- Run `convert` on a worker thread.
- On the main thread, a loop polls the `ProgressCell` every 100 ms and prints `ProgressLine::offer` output to stderr: `\r` plus a line cleared with spaces on a terminal (`std::io::IsTerminal`), a new line otherwise. `--quiet` prints nothing.
- A tokio current-thread runtime waits for `tokio::signal::ctrl_c()` and sets `request.cancel`.
- A second Ctrl-C exits at once with code 1 (the journal and temp rules keep the folder safe).
- `rezzer read <folder>` keeps its error, with the hint "use rezzer convert <folder> -o <dir>".
- Update the `rezzer-cli` module docs and the `--help` text in plain words, with no dashes as punctuation.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer --test convert --test cli`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-cli crates/rezzer
git commit -m "feat(cli): add rezzer convert with progress, stop and resume"
```

### Task 12: Navigation core

**Files:**
- Create: `crates/rezzer-collection/src/nav.rs`
- Test: `crates/rezzer-collection/tests/nav.rs`

**Interfaces:**
- Consumes: `journal::load`, `overview::facts`, `RunFile` (Tasks 4 and 8).
- Produces:
  - `pub struct Nav` opened by `Nav::open(output: &Path) -> Result<Nav, NavError>` (opens the output root; finds runs as subfolders holding `.rezzer/run.json`)
  - `pub fn resolve(&self, address: Option<&str>) -> Result<Target, NavError>`. With no address: the only run's root, or with several runs a root listing of runs. `pub enum Target { Root, Level(String), Unit(String), Part(String) }`.
  - `pub fn overview(&self, address: Option<&str>, page: usize) -> Result<Paged, NavError>`. A level of a `Done` run gives its `_overview.md`. A running or stopped run gives the overview computed live from the journal, under the first line "This run is not finished: counts so far."
  - `pub fn list(&self, address: Option<&str>, page: usize) -> Result<ListPage, NavError>`
  - `pub fn read(&self, address: &str, page: usize) -> Result<Paged, NavError>` (a unit's main file or a part file, paged with `paginate(page_tokens)`)
  - `pub struct Paged { pub address: String, pub page: usize, pub pages: usize, pub markdown: String }`
  - `pub struct ListItem { pub address: String, pub kind: String, pub name: String, pub size: u64, pub date: Option<String>, pub losses: u64 }`, `pub struct ListPage { pub address: String, pub page: usize, pub pages: usize, pub total: u64, pub items: Vec<ListItem> }`
  - `ListPage::to_markdown(&self) -> String` (a table plus "Page 1 of 3, 245 items")
  - `NavError` messages name the address and say what to do.

Children come from the journal's `parent` field, not from a folder scan, so a mailbox level can list documents that live in `mail/` (mail design section 6a). Order: by address bytes for files (spec section 7). Paging: `PAGE_ITEMS` per page.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn list_pages_children_with_total_and_page_count() {
    // 245 files in one folder: page 1 has 100 items, pages == 3, total == 245; page 3 has 45; page 4 is an error
}

#[test]
fn a_page_of_100_longest_names_stays_under_page_tokens() {
    // 100 children with 120-byte names: ListPage::to_markdown fits rezzer_limits default page_tokens
}

#[test]
fn list_follows_the_parent_key_not_the_folder() {
    // a hand-made journal entry with outputs mail/k1.md and parent run/Inbox appears in list(run/Inbox)
}

#[test]
fn read_pages_a_unit_and_reaches_its_parts() { /* unit with parts: list(unit) gives parts; read(part) works */ }

#[test]
fn overview_of_a_running_run_is_counted_live() { /* RunFile status Running, journal with 2 entries */ }

#[test]
fn addresses_that_leave_the_output_are_refused() {
    for bad in ["../x", "/etc/passwd", "run/..", "run\\a", "", "run//a"] {
        assert!(nav.read(bad, 1).is_err(), "{bad}");
    }
    // a symlink planted at out/run/sub -> /etc: read("run/sub/passwd") is refused, no byte read
}

#[test]
fn several_runs_list_the_runs_at_the_root() { /* two sources in one output */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-collection --test nav`
Expected: FAIL.

- [ ] **Step 3: Implement.** Every address is split on `/`, and each part must pass `rezzer_pipeline::is_plain_component` (Task 1). Files are reached from the output root `Folder` by `sub` per part (no follow) and `open_file` at the end. The journal of the run named by the first part is loaded per call. Loading is bounded by the entry limit, and the count of entries read is the counted-work measure.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-collection`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-collection
git commit -m "feat(collection): add overview, list and read over a converted collection"
```

### Task 13: CLI navigation commands

**Files:**
- Create: `crates/rezzer-cli/src/nav.rs`
- Modify: `crates/rezzer-cli/src/lib.rs` (`Overview`, `List`; `ReadArgs` gains an optional second positional `address`)
- Test: `crates/rezzer/tests/nav.rs` (new)

**Interfaces:**
- Consumes: `Nav` (Task 12).
- Produces:
  - `rezzer overview <DIR> [ADDRESS] [--page N]`
  - `rezzer list <DIR> [ADDRESS] [--page N]`
  - `rezzer read <DIR> <ADDRESS> [--page N]` (Q4)
  - Output to stdout. Exit 0, or 1 with `rezzer: <message>`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn list_then_read_walks_a_converted_folder() {
    // convert, then `rezzer list out src` shows a.txt and sub; `rezzer read out src/a.txt` prints the unit
}

#[test]
fn read_with_one_argument_still_reads_a_file() { /* rezzer read a.txt: today's output, byte-equal */ }

#[test]
fn read_of_a_folder_with_one_argument_explains_both_ways() { /* exit 1, message from Q4 */ }

#[test]
fn page_past_the_end_names_the_page_count() { /* "page 4 of 3" style message, exit 1 */ }

#[test]
fn navigation_works_while_a_run_is_stopped() { /* after a killed run: overview says not finished */ }

#[test]
fn list_of_a_stopped_run_shows_its_subfolders() { /* cancelled after 1 unit: list out src shows sub */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer --test nav`
Expected: FAIL.

- [ ] **Step 3: Implement** the commands as thin wrappers over `Nav`. `--page` defaults to 1. The `--page` of today's file `read` keeps its meaning. With two positionals, `--json`, `-o` and the read options are refused with a usage error naming the navigation form.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer --test nav --test cli`
Expected: PASS.

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-cli crates/rezzer
git commit -m "feat(cli): add overview, list and read for converted collections"
```

### Task 14a: MCP job start from `rez` and the `job` tool

**Files:**
- Create: `crates/rezzer-mcp/src/jobs.rs`
- Modify: `crates/rezzer-mcp/src/lib.rs` (tool `job`; `stop_running_reads` also cancels jobs), `crates/rezzer-mcp/src/tools.rs` (`rez` starts a job for a folder or ZIP; `RezParams` doc text; `include_hidden`), `crates/rezzer-mcp/Cargo.toml` (dep `rezzer-collection`)
- Test: `crates/rezzer-mcp/tests/collection.rs` (new)

**Interfaces:**
- Consumes: `convert`, `ConvertOptions`, `ProgressCell`, `Progress`, `Summary`.
- Produces:
  - `pub struct Jobs`: `start(&self, pipeline: Arc<Pipeline>, opts: ConvertOptions) -> String` (ids `job-1`, `job-2`, ... per server process); `status(&self, id: &str) -> Option<JobStatus>`; `cancel(&self, id: &str) -> bool`; `cancel_all(&self)`
  - `pub struct JobStatus { pub id: String, pub state: &'static str /* queued|running|done|failed|cancelled */, pub output_dir: String, pub address: Option<String>, pub progress: Progress, pub summary: Option<Summary>, pub message: Option<String> }`
  - `rez` with `path` (a folder, or a file detected as ZIP) and `output_dir` returns `{ "status": "started", "job_id", "output_dir", "address" }` at once. Without `output_dir` it fails with "<path> is a folder: give output_dir to convert it, then use overview, list and read". A ZIP given as a `file` data URI with `output_dir` starts a job too (Q12).
  - Tool `job { job_id, cancel?: bool, wait_seconds?: 0..=50 }`. While waiting it sends `notify_progress` once a second when the call carries a progress token (`context.meta.get_progress_token()`, `ProgressNotificationParam::new(token, done as f64)` with `total` and `message` set after construction, since the struct is non-exhaustive).

- [ ] **Step 1: Write the failing tests** (rmcp client over an in-memory duplex, as `tests/mcp.rs` does)

```rust
#[tokio::test]
async fn rez_on_a_folder_needs_output_dir() { /* error text from above, structured status failed */ }

#[tokio::test]
async fn rez_on_a_folder_starts_a_job_and_job_reports_done() {
    // rez {path: src, output_dir: out} -> job_id; job {job_id, wait_seconds: 50} -> state done, summary.read == 3
}

#[tokio::test]
async fn job_wait_sends_progress_with_the_callers_token() {
    // call job with _meta.progressToken = "t1" on a 50-file folder: >= 1 progress notification with
    // token "t1", progress non-decreasing, total == 50 once known
}

#[tokio::test]
async fn job_cancel_stops_the_run_and_resume_finishes_it() {
    // cancel -> state cancelled, RunFile status stopped; rez again -> new job; done with unchanged > 0
}

#[tokio::test]
async fn closing_the_connection_stops_running_jobs() {
    // drop the client during a run; the run's RunFile ends in status stopped (poll the file in a bounded loop)
}

#[tokio::test]
async fn a_zip_data_uri_with_output_dir_starts_a_job() { /* small zip as a data: URI */ }

#[tokio::test]
async fn an_unknown_job_id_is_a_failed_result() { /* names the id */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-mcp --test collection`
Expected: FAIL.

- [ ] **Step 3: Implement.** Each job runs `convert` on its own `std::thread`, and `Jobs` keeps the join handle, the `CancelToken` and the `ProgressCell`. `job` waits with `tokio::time::sleep(1 s)` steps, up to `wait_seconds`, reads the cell each step, and sends a notification only when the snapshot changed (`progress` = done, `total`, `message` = the phase line). `stop_running_reads` calls `cancel_all`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-mcp`
Expected: PASS. Existing snapshots change only for the new `job` tool in `tools/list` (review the diff).

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-mcp
git commit -m "feat(mcp): start folder and ZIP jobs from rez and report them with job"
```

### Task 14b: MCP navigation tools

**Files:**
- Create: `crates/rezzer-mcp/src/nav_tools.rs`
- Modify: `crates/rezzer-mcp/src/lib.rs` (tools `overview`, `list`, `read`; `INSTRUCTIONS` names the folder flow)
- Test: `crates/rezzer-mcp/tests/collection.rs`

**Interfaces:**
- Consumes: `Nav`, `Paged`, `ListPage` (Task 12); `Jobs` (Task 14a).
- Produces: tools `overview { output_dir, address?, page? }`, `list { output_dir, address?, page? }`, `read { output_dir, address, page? }`. The text is the Markdown page, and the structured content is the `Paged` or `ListPage` fields.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test]
async fn navigation_after_a_job_lists_and_reads() {
    // after a done job: list {output_dir: out, address: "src"} gives 3 items; read gives the unit's page 1
}

#[tokio::test]
async fn navigation_tools_refuse_addresses_that_leave_the_output() { /* "../x" -> failed result */ }

#[tokio::test]
async fn tools_list_names_the_new_tools_with_schemas() { /* job, overview, list, read present */ }

#[tokio::test]
async fn navigation_during_a_running_job_shows_what_is_done() { /* overview says not finished */ }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo nextest run -p rezzer-mcp --test collection`
Expected: FAIL.

- [ ] **Step 3: Implement** the three tools as thin wrappers over `Nav` on the blocking pool, as `inspect` is today. Tool descriptions and `INSTRUCTIONS` use plain words with no dashes as punctuation, and say that a folder needs `output_dir` and that the result is read with `overview`, `list` and `read`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo nextest run -p rezzer-mcp`
Expected: PASS (review the `tools/list` snapshot diff).

- [ ] **Step 5: Commit with the controller's commit form (leak check included), message:**

```bash
git add crates/rezzer-mcp
git commit -m "feat(mcp): add overview, list and read tools for converted collections"
```

---

## Left out of this plan (with reasons)

- **TAR and compressed TAR:** outside the 0.2.0 cut (roadmap). `ContainerReader` leaves room for it.
- **HTTP MCP progress and the upload size cap (spec section 11):** server mode, sub-project 2.
- **MCP Tasks (SEP-2663):** deferred (Q5). The `job` tool covers polling and progress.
- **The measurement task and the benchmark harness (spec sections 9 and 12a):** the roadmap says benchmark numbers are no release gate. The counted-work tests here bound the work per unit and per re-run instead.
- **Peak memory in the run summary (spec section 10):** it needs a platform call (`getrusage`) outside the forbid-unsafe crates, and the numbers are orientation only. The summary stores counts and seconds.
- **A File read that passes the inline time limit continuing as a job (spec section 8):** not in the cut. A single file still reads inline as today.
- **The splitter for large single documents:** it exists already (OKF import pass, `render_output` parts). Collection units reuse today's bundle naming (`<main>.md`, `<stem>.parts/`, `<stem>.assets/`), not the `<name>/` sibling folder of the OKF design 8a.3 (the code wins).
- **The `asset` tool:** plan 7.
- **Mail walkers, the mail key, `mail/` and `attachment/` documents:** the mail plan. This plan reserves the names (Task 3), puts outputs in the journal relative to the output root (Task 4), lists children by the `parent` key (Task 12) and refuses an output folder named `mail` or `attachment` (Task 6). Counting removals across runs that share an output under `mail/` or `attachment/` is left to the mail plan (Q16).

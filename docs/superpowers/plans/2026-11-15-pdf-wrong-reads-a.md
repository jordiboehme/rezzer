# PDF Wrong Reads (0.1.1 part 2a) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rezzer 0.1.1 ships with no known wrong read of the PDF reader. Part 2a brings the three-outcome scorecard and a per-fact bar to the 0.1.1 branch, fixes the check and truth problems, fixes the glued marker (A8) and the cut list numbers (A1), and closes three open findings of the part 1 review (I3, I4, M6). It ends with a measured wrong count of 177 (from 406). Part 2b (`2026-11-15-pdf-wrong-reads-b.md`) takes it to 0.

**Architecture:** Tasks a1 and a2 port the held, missing and wrong outcomes (existing fact kinds only), add the per-fact bar and the rescore tool, prove the port on v0.1.0, fix the check artefacts and the truth problems and measure the baseline. Task a3 fixes A8 in the engine. Tasks a4 to a6 close the part 1 findings, one commit and one bar each. Tasks a7 to a9 fix A1 in three steps: model and renderer, then the readers, then the scorecard view and the truth.

**Tech Stack:** Rust workspace (rezzer-model, rezzer-render, layoutregions, rezzer-read-pdf, rezzer-read-markdown, devtools/scorecard), cargo nextest, the measure scripts in `scripts/measure/`.

**Spec:** there is no separate spec. The binding inputs are, in this order:
- The owner's decisions (2026-11-15): all groups A1 to A7 go into 0.1.1; a raised footnote marker glued to a form label (`Stkl1` in a generated shape) is a wrong read too (group A8); the part 1 review findings I3, I4 and M6 go into this plan; the rulings on the review of this plan (a support count for A5, an aligned laid-out block for A2 whose column check may only stop a loss, contrast evidence for A6, a per-fact diff for every task, two files of 8 to 12 tasks).
- The investigation of 2026-11-15 of the wrong reads. What a task needs of it is restated below in neutral words; its measure results stay in `~/.cache/rezzer-measure-wrong/sc` (`check-<set>.txt` hold the WRONG and MISSING fact lines, `dump/<set>/` the reads, scored with the 0.1.0 reader and the office tool `88fa1c79`). Read the fact lines there; never copy form text from them into code, tests, commits, reports or docs.
- `/Users/jordi/git/rezzer-pdf/AGENTS.md`, section "Layout engine principles" (same text as the AGENTS.md of this repo).
- The region engine design: `/Users/jordi/git/rezzer-pdf/docs/superpowers/specs/2026-11-02-rezzer-region-engine-design.md` ("Anti-goals", "Behaviour at the limits: the spatial fallback", "Tests and the release bar") and its code map `2026-11-02-region-engine-code-map.md`.
- The three-outcome scorecard on branch `feat/office-readers` (`/Users/jordi/git/rezzer-office`), commits `dd78c1c1`, `b197b77b` and `4fc28582` only.

**Where:** `/Users/jordi/git/rezzer-code`. Precondition (controller, not a task): part 1 (`fix/pdf-code-blocks`) has its final review fixes committed; the controller creates branch `fix/pdf-wrong-reads` from that tip. Call that tip `P1` (8-character hash) in every measure below.

## Global Constraints

- Before every cargo run `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"` and check /Users/jordi/.cache/rust-quiet.lock does not exist (never delete it; wait)
- Each commit runs `out=$(python3 -I /Users/jordi/.cache/rezzer-private-check/leakcheck.py /Users/jordi/git/rezzer-code origin/main) && echo "$out" && [ "$out" = clean ] && git commit -m "<message>"` (the leak check prints the deny-list line number, not the line of the checked file)
- Plain conventional commits, no AI attribution, no co-author lines
- No em or en dashes
- Neutral invented English words in tests
- Never push, stash, reset --hard, clean, pkill or killall
- No subagents (this binds each task's implementer; the controller runs the plan subagent-driven)
- Never read, list or name anything under /Users/jordi/Downloads or ~/.cache/rezzer-private-check
- The one exception to the line above: run the leak check exactly as the commit line gives it
- Measure folder `MEASURE_HOME=$HOME/.cache/rezzer-measure-code`, forms `MEASURE_FORMS=/Users/jordi/.cache/rezzer-forms-search`, scorecard.sh takes a commit hash, not HEAD
- Name a public form by its file name and page only. Never quote its text (labels, headings, values) in code, tests, comments, commit messages, task reports or docs: describe its shape in your own neutral words
- `MODEL_VERSION` stays 1. A new model field is optional (`#[serde(default, skip_serializing_if = ...)]`): the JSON of 0.1.1 reads back in a 0.1.0 consumer, and the JSON of a document without the new data is byte for byte as in 0.1.0. No model version 2 type and no office fact kind comes into this branch
- Layout engine principles (AGENTS.md): a wrong value is worse than an honest fallback; a fix starts from a real failure and its path trace, and its red test fails through the same path before the fix; general rules go in `crates/formats/layoutregions`, a reader rule only for what is specific to PDF (glyphs, fonts, tags, widgets); thresholds come from the document with support counts and soft ramps; every new constant has a reason in a comment and a test that moves it both ways (a constant in points has a written reason why it cannot be a share of the text size); metamorphic pins only go down; when a rule keeps failing, change the output instead of tuning the cue again
- No new dependency. New files start with the MPL-2.0 header the other files carry
- Public text (`docs/formats/pdf.md`, `release-notes/v0.1.1.md`): short plain sentences, everyday words, no idioms, no Oxford comma, no em or en dashes, no internal names (no group letters, finding numbers, task names, branch or file names of this plan)

### The measure, the per-fact bar and the reasons

Every task from a3 on ends with this measure (Task a1 builds the two tools it uses). The task's tree is committed first; `B` is the commit of the task before, `C` this one:

```bash
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cd /Users/jordi/git/rezzer-code
C=$(git rev-parse --short=8 HEAD); B=<the commit of the task before>
export MEASURE_HOME=$HOME/.cache/rezzer-measure-code MEASURE_FORMS=/Users/jordi/.cache/rezzer-forms-search MEASURE_LOCK=/Users/jordi/.cache/rust-quiet.lock
scripts/measure/scorecard.sh "$C" "$MEASURE_HOME/sc-$C"
scripts/measure/rescore.sh "$C" "$MEASURE_HOME/sc-$B" "$MEASURE_HOME/sc-$B-by-$C" "$MEASURE_HOME/sc-$C/truth"   # B's reads, C's tool and C's truth
target/release/scorecard bar "$MEASURE_HOME/sc-$B-by-$C" "$MEASURE_HOME/sc-$C"
```

- **The bar** (`scorecard bar <before-dir> <after-dir>`, Task a1) compares two scored folders on the same tool and truth. It prints every fact whose verdict changed (set, file, fact text, verdict before and after) and every set, half and class whose `wrong` rose or `passed` dropped. It exits 1 when a count broke, a fact is new in `WRONG`, or a fact that was held is not held now; `--allow <file>` names facts (set, file, fact text, reason) that part 2b's honest fallbacks may turn from held to missing, each one listed, nothing else.
- **The reasons:** the task report lists every fact the bar printed, each with its reason. The standard measure holds tool and truth fixed, so every change it shows is the reader's. A task that changes the check also runs `scripts/measure/rescore.sh "$B" "$MEASURE_HOME/sc-$C" "$MEASURE_HOME/sc-$C-by-$B"` (this task's reads with the old tool) and `scorecard bar "$MEASURE_HOME/sc-$C-by-$B" "$MEASURE_HOME/sc-$C"`: those changes are the check's. A task that changes the truth runs the same with the old truth (`rescore.sh` with its truth argument): those changes are the truth's. A change no rule of the task names blocks the task.
- **The read:** for every file and variant whose dump changed (`diff -r` of the two `dump/` folders), read the changed part of the `.md` and say in the task report in one line why it is better or the same (file and page, the shape in neutral words). A changed line that is worse blocks the task.
- **Expected wrong counts** are given per task, with the 0.1.0 reader measure in brackets. Any difference from the expected number is a finding: report it with the fact lines before the commit.

### Making the truth again (Tasks a3 if needed, a9)

The truth of tagged files is made from the tagged read, so a task that changes the tagged read or the view makes it again, and guards it:
1. Corpus: `scripts/measure/truth.sh tests/corpus/pdf "$MEASURE_HOME/truth-corpus-<task>"`, diff against `tests/scorecard/corpus`. Forms: rename `$MEASURE_HOME/truth/forms` to `$MEASURE_HOME/truth/forms-<before task>` (never delete a truth folder), run `scripts/measure/truth.sh /Users/jordi/.cache/rezzer-forms-search "$MEASURE_HOME/truth/forms"`.
2. Every changed fact line gets a cause in the report (the task's rule, or a named change of the part 1 reader or an earlier task). A line no cause explains blocks.
3. Hard check: no fact line that is `WRONG` or `MISSING` in the Task a2 baseline may vanish from the new truth, except a line the task's rule rewrites (for a9: a list item fact that gains its number); list each line that goes.
4. Score `B`'s reads on both truths with this task's tool (`rescore.sh` with the truth argument) and list every verdict the truth moved.

### Gate (the last verification step of every task)

```bash
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cargo nextest run --workspace
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all --check
cargo nextest run -p rezzer --test corpus
cargo run --release -p rezzer-read-pdf --example region-report -- counts tests/corpus/pdf /Users/jordi/.cache/rezzer-forms-search
cargo nextest run -p rezzer-read-pdf --test variants --run-ignored only generated_region_counts
```

Expected: every command exits 0. A changed snapshot line, a moved region count or a moved generated region count is allowed only with a one-line reason in the task report. The clippy runs for `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc` and `cargo deny` run in the closing task of part 2b and in any task that touches a `Cargo.toml`.

## Review Focus

1. A list number of ten digits or more, a list that starts at 0, a long list whose last number passes 9 digits, three adjacent lists, and an ordered list that does not start at 1 right after a paragraph line or nested right after the lead line of an item: the number must survive the Markdown and a CommonMark parse (tests in Task a7).
2. A raised part that belongs to its word, inside a label: an ordinal (`21st`), a unit with a raised 2 or 3 (`m2`, `cm3`) at the end of a label; and the same outside labels (tests in Task a3).
3. A short line without an end mark (a name, a town line, a short title) over a label line keeps its line break; only a wrapped line without an end mark loses it (tests in Task a6).
4. A page of two columns with code in one of them, a page with code beside a drawn table, a page with a monospaced data column: one judgement of the face, every run in one region (tests in Task a4).
5. A tagged list whose labels jump, a tagged label with its number in its own span, and a list item fact of the truth that loses its number: the list parts, the number stays, the truth guard catches the loss (tests in Tasks a8 and a9).

---

## Task a1: The three outcomes, ported and proven on v0.1.0

**Why:** today the scorecard on this branch knows only passed and failed. This task ports the outcomes alone, so that its result can be checked line for line against the investigation (which used the office tool on the 0.1.0 reader). No check rule changes here.

**Files:**
- Modify: `crates/devtools/scorecard/src/check.rs`, `src/report.rs`, `src/doc.rs`, `src/main.rs`, `src/generate/fields.rs`, `src/generate/tagged.rs`, `crates/devtools/scorecard/README.md`, `tests/checks.rs`, `tests/cli.rs`
- Modify: `crates/readers/rezzer-read-pdf/tests/scorecard.rs`, `tests/variants/main.rs` (the `.pass()` calls)
- Modify: `scripts/measure/scorecard.sh` (header comment; `TRUTH_forms=${MEASURE_TRUTH_FORMS:-$MEASURE_HOME/truth/forms}`; copy the corpus and forms truth it used into `$OUT/truth/corpus` and `$OUT/truth/forms`, so a scored folder holds all its truth)
- Create: `scripts/measure/rescore.sh`

**Interfaces:**
- Produces, in `scorecard::check`: `pub enum Verdict { Held, Missing, Wrong }` with `name()`; `pub struct Outcome { pub verdict: Verdict, pub place: Place }` with `pub fn pass(&self) -> bool`; `pub fn check(view: &View, fact: &Fact) -> Outcome`.
- Produces, in `scorecard::report`: `Counts { passed, total, wrong, missing }`; `pub const FLOOR: u32 = 50`; the score TSV head `set\thalf\tclass\tpassed\ttotal\tunread_files\twrong\tmissing`; `pub fn bar(before: &Path, after: &Path, allow: Option<&str>) -> Result<Bar, String>` with `pub struct Bar { pub changed: Vec<FactChange>, pub broken: Vec<String> }` and `pub struct FactChange { pub set: String, pub file: String, pub fact: String, pub before: Verdict, pub after: Verdict }` (a fact absent from the `check-<set>.txt` of a file that has a read is `Held`).
- Produces, the command `scorecard bar [--allow <file>] <before-dir> <after-dir>`: prints the changes and the breaks; exits 1 on a break (a count, a new `WRONG`, a held fact not held and not allowed), 2 on an error.
- Produces, `scripts/measure/rescore.sh <tool-commit> <scored-dir> <out-dir> [truth-dir]`: builds the scorecard tool of `<tool-commit>` in a worktree `$MEASURE_HOME/tool` (target `$MEASURE_HOME/tool-target`), checks the dumps of `<scored-dir>` against its truth (or the truth in `[truth-dir]`, laid out as `<scored-dir>/truth`) and writes the TSVs and `check-<set>.txt` into `<out-dir>`. It reads no PDF. Its first output line names the tool commit and the truth folder it used, and it writes the same line into `<out-dir>/rescore.txt`.

### The port (take and drop)

A cherry-pick does not apply: `dd78c1c1` mixes the outcomes with office kinds that need model version 2. Port by hand, reading the three commits with `git -C /Users/jordi/git/rezzer-office show <commit>`.

- **Take:** `Verdict`, `Outcome.verdict` and `pass()`; `lost()`; `not_held()` for `Row`, `SameRow`, `CellUnder`, `Pair` (with `pairs`, `Part`, `paired_otherwise`), `Heading`, `Link`, `NotRow`, `Order` and `Text`; `is_negative()` (true for `NotRow` only here); `check()` with its order of held, lost and not held; `Counts.wrong` and `missing`; `FLOOR` and `class_share`; the 8-field TSV and `rows(tsv, &[6, 8])`; `line_pairs_of` (read once per view); `WRONG` and `MISSING` in `--names` output; the README text on the verdicts and the floor; the `.pass` to `.pass()` changes; the verdict tests of `tests/checks.rs` and `tests/cli.rs` that use only these kinds (`pair_held`, `pair_wrong`, `pair_missing`, `pair_lost_is_wrong`, `row_held`, `row_wrong`, `row_missing`, `cell_under_held`, `cell_under_wrong`, `cell_under_missing`, `not_row_held`, `not_row_wrong`, `heading_held`, `heading_wrong`, `heading_missing`, `order_held_and_wrong`, `text_held`, `text_lost_is_wrong`, `link_held_and_missing`, the TSV and summary tests of `cli.rs`).
- **Drop:** `NotPair`, `NotCellUnder`, `Side`, `NotSide`, `Edge`, `NotEdge`; the classes `Side`, `Edge`, `Mark`, `Chart`, `Hidden` and `Class::FIRST` (`Class::ALL` stays the six classes); `SideView`, `TermView`, `GraphView` and the `Sides`, `Terms`, `Diagram`, `Placed` and slide-title arms of `doc.rs`; the `MAX_NESTING` depth guard (the 0.1.1 model has no such constant); `count_facts` and `scorecard office count`; the docx and pptx `.gitkeep` folders; the separators `::`, `->`, `--`.
- **Keep from this branch:** `RegionKind::Preformatted => "preformatted"` in `kind_name` (part 1). Do not copy an office file over a file of this branch.

### Steps

- [ ] **Step 1: Port the tests and write the tool tests (red).** The verdict tests above, and in the report tests: `bar_lists_every_fact_whose_verdict_changed` (two scored folders built in a temp dir: one fact held then missing, one wrong then held; both listed); `bar_breaks_on_a_new_wrong_fact_even_when_the_counts_hold` (one fact turns wrong, another turns held in the same class: exit 1); `bar_breaks_on_a_rise_of_wrong_and_a_drop_of_passed`; `bar_takes_an_allowed_fact_from_held_to_missing_only` (allowed held to missing passes; the same fact to wrong breaks).
- [ ] **Step 2: Run them.** `cargo nextest run -p scorecard`. Expected: they do not compile.
- [ ] **Step 3: Port, build `bar` and the two script changes.** `rescore.sh` sources `common.sh`, builds the tool of `<tool-commit>` in its worktree and runs `scorecard check --names --set <set> --tsv ... --regions-tsv ...` per set as `scorecard.sh` does, then `scorecard summary`.
- [ ] **Step 4: Run** `cargo nextest run -p scorecard -p rezzer-read-pdf --test scorecard --test variants`. Expected: PASS.
- [ ] **Step 5: Gate and commit.** `feat(scorecard): tell wrong from missing and compare two scorecards fact by fact`. Call it `A1C`.
- [ ] **Step 6: Prove the port on v0.1.0.** `scripts/measure/scorecard.sh <v0.1.0 short hash> "$MEASURE_HOME/sc-v010-by-A1C"`, with the forms truth the investigation used (`~/.cache/rezzer-measure-wrong/sc/truth`: point `MEASURE_TRUTH_FORMS` at a copy laid out as a forms truth folder). Compare its `WRONG` lines with `~/.cache/rezzer-measure-wrong/sc/check-*.txt`: the same 406 lines, line for line. A difference is a port fault: fix it before going on. The tag has the `dump_generated_reads` test and the `region-report dump` example, so the run works there; a failed dump at the tag is a tool fault to report, never a reason to skip this proof.
- [ ] **Step 7: The effect of part 1.** `scripts/measure/scorecard.sh P1 "$MEASURE_HOME/sc-P1"` (with the forms truth of `$MEASURE_HOME/truth/forms`) and `scorecard bar "$MEASURE_HOME/sc-v010-by-A1C" "$MEASURE_HOME/sc-P1"` (when the two forms truths differ, rescore first so both sides use one truth). List every fact part 1 moved, each with its cause (code blocks, colon lines). A new `WRONG` fact here is a part 1 wrong read: it joins the groups of this plan with its trace, it is not hidden.

---

## Task a2: Check fixes, truth fixes, glued-marker truth and the baseline

**Why:** 41 of the 406 wrong facts are check artefacts (kind b) and 178 truth problems (kind c). They are fixed here, on the dumps of `P1`, so that the count shows only true wrong reads.

**Files:**
- Modify: `crates/devtools/scorecard/src/check.rs`, `src/doc.rs`, `src/text.rs`, `src/generate/mod.rs`, `tests/checks.rs`
- Modify: `crates/readers/rezzer-read-pdf/tests/variants/main.rs` (`want_facts`), `tests/variants/known.rs`, `tests/form_fields/shapes.rs` (`Built::markers`), `tests/form_fields/check.rs` (`bare`), `tests/form_fields/main.rs`
- Modify (by hand, one line): the one text fact with leader dots in `tests/scorecard/corpus/irs-f1040-2025.pdf.facts`

**Interfaces:**
- Consumes: `check`, `Verdict`, `bar`, `rescore.sh` of a1.
- Produces: `Built::markers: Vec<(&'static str, &'static str)>` (`("Stkl", "1")`, `("Satz %", "8")`); `fn split(view: &View, term: &Term) -> bool` in `check.rs`.

### The fixes

- **B1, split text (28 facts):** every word stands in the read, in order, but in two adjacent units: a label and its value in two cells, the lines of a header cell as adjacent paragraphs, a title line apart from its sentence, the lead of a tagged paragraph read as two blocks. `split(view, term)`: over consecutive non-empty units in view order, the term starts at a word of one unit and that unit's text from there is a start of the term, every unit after it is a whole part of the term, and the last unit starts with the rest of it. When the term is a whole block (an exact text, or a `~` text of fewer than 10 words), the last unit ends where the term ends. When the units are cells of one table row, the row holds no other filled cell (this keeps three wrong reads of A3 visible: score lines whose row holds a third cell from another column). `lost()` is false for a split term; `not_held` gives `Missing` for a split `Text` fact. Not the looser "the text stands in `view.stream`": that also clears the five A4 wrong reads.
- **B2, soft hyphen and line-end hyphen (4 facts):** in `text::norm`, U+00AD followed by white space reads as `-` and the white space goes; U+00AD elsewhere is dropped; a hyphen after a letter, then one space, then a letter loses the space. A space before the hyphen (`a - b`) keeps it. `doc.rs` `unit()` joins the lines of a unit after `norm` ran on each line, so it runs `norm` over the joined text too.
- **B4, a bullet in a tagged heading (3 facts):** in `text::norm`, a text that starts with U+2022 and white space loses both.
- **B5, a short value in several columns (3 facts):** `not_held` for `CellUnder` is `Wrong` only when the value matches exactly one cell of a table that also holds the header; else `Missing`.
- **C2, leader dots (1 fact):** `generate::lead` leaves out every word that is only dots before it takes the lead words. Fact terms are normalised when parsed, so B2 and B4 work on the truth files as they are; only the leader-dot fact of `irs-f1040-2025.pdf.facts` is rewritten by hand to what `lead` now gives. No truth is made again here.
- **C1, glued marker (177 facts):** under the owner's ruling `Stkl1` is wrong, so the truth asks for the marker set apart, as `docs/formats/pdf.md` already promises ("A raised number that the legend does not explain stays text, set apart from its word"). `want_facts` writes the pair of a marked label as `Term::exact("<label> <marker>")` (`pair: Stkl 1 == 3`); not a `~` label, because `find_words` checks no word bound after a `%`, so `~Satz %` would accept `Satz %8`. `bare(l, b)` strips a marker only when white space stands before it. The shapes with markers ("header grid", "F1 to F3", "grids side by side", and the form_fields pay slip page) then break `Inv::ClearPairs` (`check_page` does not find the label). Pin each break in `known.rs` (cause `Cause::Class("0.1.1 glued marker")`) and in the `KNOWN` lists of `form_fields/main.rs`; a form_fields test that asserts `check_fields` is empty on such a page (for example `rate_over_its_divider_pairs_by_its_mark`) asserts exactly the `ClearPairs` break of the marked labels instead. This is the one allowed rise of pins; Task a3, right after this one, takes them out.
- **B3 (3 facts)** goes away with A1 (Task a9).

### Steps

- [ ] **Step 1: Write the failing tests** in `tests/checks.rs`, through `View::of` on a built `Document`:
  - `a_text_over_two_adjacent_units_is_split_and_missing`: cells `Amount due:` and `12.34` of a row of two cells; `text: Amount due: 12.34`: `Missing`.
  - `a_split_over_a_row_with_a_third_cell_is_lost`: the same two cells and a third cell `Brim` in the row: `Wrong`.
  - `a_text_glued_to_other_text_is_still_lost`: units `Filed as` and `alone, b Further sums`; `text: ~Filed as alone,`: `Wrong` (a short `~` text is a whole block, the last unit runs on: the A4 case).
  - `a_whole_block_must_end_where_the_term_ends`: units `Swirl` and `Lorem ipsum dolor sit amet`: exact `text: Swirl Lorem ipsum dolor sit amet` is `Missing`; with `Lorem ipsum dolor sit amet more`: `Wrong`.
  - `a_long_lead_may_end_inside_its_last_unit`: a `~` text of 10 words over two adjacent units whose last one runs on: `Missing`.
  - `a_soft_hyphen_and_a_line_end_hyphen_read_alike`: a cell `QUILL-<br>WORK` holds `row: QUILL-WORK`; paragraph lines `the quill-` and `work goes on` hold both `text: the quill\u{AD} work goes on` and `text: the quill-work goes on`; `norm("a - b") == "a - b"`, `norm("mid\u{AD}way") == "midway"`.
  - `a_leading_bullet_is_no_text`: a list item `Guide 17` holds `text: \u{2022} Guide 17`; `norm("a \u{2022} b") == "a \u{2022} b"`.
  - `cell_under_a_value_in_two_columns_is_missing`: headers `Test A` and `Test B`; `7.` under `Test B` and under a third header: `cell_under: Test A => 7.` is `Missing`; with `7.` once, under `Test B`: `Wrong`.
  - `leader_dots_are_no_lead_words` (`generate/mod.rs` tests): `lead("Tick if (see notes) . . . . . 1a", 5) == "Tick if (see notes) 1a"`.
  - `a_raised_marker_is_wanted_set_apart` (`tests/variants/main.rs`): the facts of "header grid" hold `pair: Stkl 1 == 3 [pair]` and no `pair: Stkl == 3 [pair]`.
- [ ] **Step 2: Run them.** `cargo nextest run -p scorecard -p rezzer-read-pdf --test variants --test form_fields`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement the fixes,** then pin the glued-marker breaks exactly as reported.
- [ ] **Step 4: Run** `cargo nextest run -p scorecard -p rezzer-read-pdf`. Expected: PASS.
- [ ] **Step 5: Gate and commit.** `fix(scorecard): read split and hyphenated text, judge a value in two columns and want a raised marker set apart`. Call it `A2C`.
- [ ] **Step 6: Measure and reasons.** First `scripts/measure/scorecard.sh A2C "$MEASURE_HOME/sc-A2C"` (it carries the new generated wants and the hand edit in `sc-A2C/truth`); its `dump/` equals that of `sc-P1` (no reader code moved). Then `scripts/measure/rescore.sh A2C "$MEASURE_HOME/sc-P1" "$MEASURE_HOME/sc-P1-by-A2C" "$MEASURE_HOME/sc-A2C/truth"` and `scorecard bar "$MEASURE_HOME/sc-P1" "$MEASURE_HOME/sc-P1-by-A2C"` (same reads, the old tool and truth against the new ones: every change is the check's or the truth's). List every changed fact with its rule (B1, B2, B4, B5, C2, C1). Expected: the 28 B1, 4 B2, 3 B4, 3 B5 and 1 C2 facts leave `WRONG`; the generated pair facts change their text and stay `WRONG`; nothing else moves. The bar's break on the C1 lines is expected here (they are new fact texts); every other break blocks. If the B1 row rule turns one of the 28 back to wrong, name it with its fact line number and its row.
- [ ] **Step 7: The baseline.** Write the table of `wrong` per set, half and class from `$MEASURE_HOME/sc-A2C` into the report (it must equal `sc-P1-by-A2C`). Expected (0.1.0 reader measure; cells not listed are 0):

  | Set | Half | Class | Wrong | Groups |
  |---|---|---|---|---|
  | corpus-untagged | dev | table | 3 | A2 3 |
  | corpus-untagged | dev | text | 5 | A4 5 |
  | forms-untagged | dev | table | 23 | A1 10, B3 3, A2 5, A3 5 |
  | forms-untagged | held | table | 1 | A2 1 |
  | generated | dev | table | 86 | A5 86 |
  | generated | dev | pair | 65 | A8 65 |
  | generated | dev | order | 33 | A6 33 |
  | generated | held | pair | 112 | A8 112 |
  | generated | held | text | 39 | A7 39 |
  | **all** | | | **367** (from 406) | |

  `sc-A2C` is the `B` of Task a3.

---

## Task a3: A8, a raised marker after a label is set apart

**The failing real shape:** the generated shapes "header grid" (dev pair 65), "F1 to F3" (held pair 56) and "grids side by side" (held pair 56) print a small raised footnote number right after a label (`tests/form_fields/shapes.rs`, the small `plain(..)` runs raised over the label's baseline). The read writes the label as `Stkl1` and `Satz %8`, paired with the right value (`~/.cache/rezzer-measure-wrong/sc/dump/generated/header grid/base.md`). The page has no legend, so the documented output is the marker as text, set apart from its word.

**Path trace (confirm with `trace_shape` first):** the page has no footnote legend, so `rezzer-read-pdf/src/layout/footnotes.rs` (line 150, which sets an unexplained marker apart with a space) never sees the run. `layoutregions::extract::pairs::strips::labels_in_line(runs, line) -> Vec<Vec<usize>>` (`strips.rs` line 1411) puts a run into the label before it when `pairs::raised(r: &R, left: &R) -> bool` (`pairs.rs` line 186) holds, and the label text is built from its runs without a space (`line::apart`, `line.rs` line 312: "a smaller run after a word is a raised part of it"). `raised` is true for any run of one or two letters, digits or stars that is smaller and higher, so it also takes the `st` of an ordinal and the `2` of a unit.

**The rule (engine):** a run `raised` takes into a label is set apart (written after the label with one space) when it is digits or stars and the word before it is not a unit word. This holds after a digit too: a label that ends in a number with a marker reads `Box 4 2`, never the other number `Box 42`. Only raised letters after a digit (an ordinal) stay glued. A raised `2` or `3` after a unit word stays glued (an area or volume label). The unit words are a constant list `UNIT_WORDS` in `pairs.rs` (`m`, `cm`, `mm`, `km`, `dm`, `ft`, `yd`): its reason in a comment (a raised power after a length unit is an exponent on any form; the list is closed so that the exponent rule does not grow into a guess; `in` is left out because it is a common last word of a label in English and German, where a raised digit after it is a marker), with a both-way test. A marker the legend explains stays a footnote reference. A label that ends in `%` or a number reads as `Rate % 8` after the fix; that was weighed: the docs promise the space, the value cell stays apart, and a glued `%8` is the wrong read the owner ruled out.

Every path that builds a label text follows the rule: the strip pairs (`labels_in_line`), the header grid cells, the header cells of a ruled table, and a tagged label whose marker is its own span. Each gets a test. A path that cannot take the rule in this task is named in the report with its trace and stays a counted wrong read for part 2b; it does not vanish.

**Files:**
- Modify: `crates/formats/layoutregions/src/extract/pairs.rs` (`fn set_apart<R: LineRun>(r: &R, left: &R) -> bool`, used where a label's text is joined), `src/extract/pairs/strips.rs`, the label text of the ruled table header and of the tagged path where the trace shows a glue
- Test: `crates/formats/layoutregions/src/extract/pairs/tests.rs`, `crates/readers/rezzer-read-pdf/tests/form_fields/main.rs`, `tests/tables.rs`, `tests/variants/known.rs`

### Steps

- [ ] **Step 1: Write the failing tests,** all through `labels_in_line` or the reader:
  - `a_raised_marker_is_set_apart_from_its_label` (labels `Tally` with a raised `1`, `Rate %` with a raised `8`: `Tally 1`, `Rate % 8`); `a_raised_star_is_set_apart_from_its_label`.
  - Guards inside a label: `an_ordinal_suffix_in_a_label_stays` (`21` with a raised `st`: `21st`); `a_unit_power_in_a_label_stays` (`Floor m` with a raised `2`: `Floor m2`; `Tank cm` with a raised `3`: `Tank cm3`); `a_raised_digit_after_a_digit_is_set_apart` (`Box 4` with a raised `2`: `Box 4 2`, not `Box 42`; it FAILS before the fix, like the marker tests); `a_raised_digit_after_in_is_set_apart` (`Paid in` with a raised `3`: `Paid in 3`). The unit list moves both ways: `m` with a raised `2` stays, `mx` with a raised `2` is set apart.
  - Outside labels: `a_raised_digit_in_running_text_is_unchanged`.
  - One per path: `a_header_grid_label_with_a_marker_reads_set_apart` (form_fields, through `check_fields`, no break); `a_ruled_table_header_with_a_marker_reads_set_apart` (`tables.rs`); `a_tagged_label_with_its_marker_in_its_own_span_reads_set_apart` (`tables.rs`, tagged builder as `two_cell_tagged_table`).
- [ ] **Step 2: Run them.** `cargo nextest run -p layoutregions -p rezzer-read-pdf --test form_fields --test tables`. Expected: the marker tests FAIL; the guards PASS and must stay so.
- [ ] **Step 3: Implement `set_apart` and use it on every path** the trace shows.
- [ ] **Step 4: Unpin.** Take out every pin a2 added with cause `"0.1.1 glued marker"` and turn the changed form_fields assertions back to "no break". `cargo nextest run -p rezzer-read-pdf --test variants --test form_fields` PASS; no metamorphic pin rises.
- [ ] **Step 5: Truth.** If the tagged path changed, make the truth again (section above) and list every verdict the truth moved.
- [ ] **Step 6: Measure.** Expected wrong: minus 177 (190 [367]); generated dev pair and held pair 0. Every fact the bar prints gets its reason. A forms fact that turns wrong because its tagged truth glues a marker means the tagged path still glues: fix it here, it is the same rule.
- [ ] **Step 7: Gate and commit.** `fix(layout): write the raised marker of a label apart from it`.

---

## Task a4: I3, the face of a page is judged once

**Why:** part 1 review I3. The use of the monospaced face is judged in several places: `face_of_page` in `rezzer-read-pdf/src/layout.rs` (line 1410, on all runs with furniture out), the segmenter (`layoutregions/src/segment/mod.rs` about line 277), the typer view (`typers/mod.rs`: `block_of`, `code_face`) and `layout/today.rs` (`code_runs`, `code_face`, `code_blocks`). Part 1 put the pre-pass and the typers on `mono::code_text` with one input and one order, but `face_of_page` still judges another set of runs, so the reader and the engine can disagree on code spans and `no_spans`. The test that every run is in one region covers one generated page. This comes before the wrong-read tasks that touch table finders and the segmenter.

**The rule:** `mono::page_face(texts, per_line, edges) -> Option<PageFace>` runs once per page, on the flow the engine reads (furniture out, the set the reader gave `face_of_page`), in `RunOrder`. The engine input carries the result (`face: Option<mono::PageFace>` on the engine's page input, the type the code map names as its one input); every consumer above reads it and none judges again.

**Expected dump diff, stated before the work:** only code spans or blocks on pages where the two judgements read a different run set before. Any other changed line blocks.

**Files:**
- Modify: `crates/formats/layoutregions/src/segment/mono.rs`, `src/segment/mod.rs`, `src/typers/mod.rs`, the engine page input type; `crates/readers/rezzer-read-pdf/src/layout.rs` (`face_of_page`), `src/layout/today.rs`
- Test: `crates/formats/layoutregions/tests/mono.rs`, `crates/readers/rezzer-read-pdf/tests/code_blocks.rs`

**Interfaces:**
- Produces: `mono::page_face_calls() -> Option<u64>` (debug builds only, like `work_steps()`; `None` in release): a counter of `page_face` calls on this thread, because `work_steps()` counts all engine work.

### Steps

- [ ] **Step 1: Write the failing tests.** `the_page_face_is_judged_once_per_page` (debug, `code_blocks.rs`: read a file of three pages with code; the delta of `page_face_calls()` is 3); `every_run_is_in_one_region_on_every_code_page` (`common::assert_every_run_in_one_region` over every page of `listing_pages()`, the two-column page of `two_columns_with_code_read_the_code_once`, a page with code beside a drawn table, a page with a monospaced data column, a page with code spans in prose, and every corpus file with a monospaced run).
- [ ] **Step 2: Run them.** Expected: the count test FAILS (more than 3).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf` and the corpus test.
- [ ] **Step 5: Measure.** Expected wrong: 190, no fact changes verdict.
- [ ] **Step 6: Gate and commit.** `refactor(layout): judge the face of a page once and pass it on`.

---

## Task a5: I4, the face and span rules live in the engine

**Why:** part 1 review I4. `face_of_data(runs: &[Run], classes: &[Class]) -> bool` (`layout.rs` line 4106: more lines alone in the face than lines that hold it), `mostly_figures(text: &str) -> bool` (line 4932) and the span test in `inlines` are general rules in the reader. `face_of_data` is a second answer to the question `mono::page_face` answers, with another rule.

**The rule:** one answer for the data face: `Face::Data` from the page face of Task a4. `face_of_data` goes. Where it says data today and `page_face` does not, the red test names that shape and the engine rule takes it over (in `mono.rs`, with its reason and a both-way test). The span rule and `mostly_figures` move to `segment/mono.rs`; the reader only builds the inlines from the engine's answer.

**Expected dump diff, stated before the work:** none, or a data block where the two rules differed before. Any other changed line blocks.

**Files:**
- Modify: `crates/formats/layoutregions/src/segment/mono.rs`; `crates/readers/rezzer-read-pdf/src/layout.rs` (`face_of_data`, `mostly_figures`, `inlines`)
- Test: `crates/formats/layoutregions/tests/mono.rs`, `crates/readers/rezzer-read-pdf/tests/code_blocks.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `a_data_column_in_the_face_is_data_by_the_engine` (the shape where `face_of_data` says data today, found from its callers and tests, judged by `page_face` alone: `Face::Data`; a both-way test for any share the rule keeps); `a_span_is_judged_by_the_engine` (the span cases of the reader's tests, through `mono` alone).
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Move the rules;** no copy stays in the reader.
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf` and the corpus test.
- [ ] **Step 5: Measure.** Expected wrong: 190, no fact changes verdict.
- [ ] **Step 6: Gate and commit.** `refactor(layout): judge the data face and code spans in the engine`.

---

## Task a6: M6, a colon line breaks only where a sentence can end

**Why:** part 1 review M6. `label_line(prev, next) -> bool` (`layoutregions/src/extract/text.rs` line 643) gives a freed colon line a line break unless the line over it has no end mark (`.`, `!`, `?`, `:`, `;`) and the line itself opens with a small letter. A wrapped line that opens with a capital or a digit and parts as a short label and value gets a break also when the line over it ends in the middle of a sentence.

**The rule:** keep the break by default. Take it away only on proof that the sentence goes on: the line over it has no end mark (the five of today, the semicolon kept) and it is a wrapped line, reaching the right edge of its block within the wrap tolerance the text typer already uses (no new constant). A short line without an end mark (a name, a town, a short title) keeps the break, so its next line stays a label line.

**Files:**
- Modify: `crates/formats/layoutregions/src/extract/text.rs`
- Test: `crates/formats/layoutregions/src/extract/text/tests.rs`, `crates/readers/rezzer-read-pdf/tests/running_colons.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `a_colon_line_inside_a_wrapped_sentence_gets_no_break` (a full-width line `We ship goods to many lands far and near, and` over `Northland: 40 percent of all goods go there.`: no break); `a_short_line_without_an_end_mark_keeps_the_break` (`Quill Works` over `Phone: 12345`: a break, a label line); `a_semicolon_ends_like_today`; `a_sentence_end_keeps_the_break`. The wrap test moves both ways: the line over it short of the edge within the tolerance loses the break, clearly short keeps it.
- [ ] **Step 2: Run them.** Expected: the first FAILS.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf --test running_colons` and the corpus test; each changed snapshot line is a removed break inside a sentence (file and page).
- [ ] **Step 5: Measure.** Expected wrong: 190. A pair whose label changes its text blocks.
- [ ] **Step 6: Gate and commit.** `fix(layout): break before a colon line only where the line above can end`.

---

## Task a7: A1 part 1, a list can start at its own number (model, renderer, Markdown reader)

**Why:** group A1 (the failing shape is in Task a8). The model has no start number, so the renderer numbers every list from 1. This task adds it where no PDF read moves, so its effect is the format alone.

**Files:**
- Modify: `crates/rezzer-model/src/block.rs` (`Block::List`), every `Block::List { .. }` construction the compiler names (about 19 sites in `rezzer-model`, `rezzer-render`, `rezzer-enrich`, `rezzer-derez`, `rezzer-read-pdf`, `rezzer-read-markdown`, `devtools/scorecard` and their tests; all get `start: None` except the Markdown reader)
- Modify: `crates/rezzer-render/src/blocks.rs` (`list_block` and its two callers), `crates/readers/rezzer-read-markdown/src/builder/blocks.rs`
- Test: `crates/rezzer-model/tests/model.rs`, new fixture `crates/rezzer-model/tests/fixtures/list-0.1.0.json`, `crates/rezzer-render/tests/render.rs`, `crates/readers/rezzer-read-markdown/tests/markdown.rs`

**Interfaces:**
- Produces, `rezzer_model::Block::List`: `#[serde(default, skip_serializing_if = "Option::is_none")] start: Option<u32>`: the number of the first item of an ordered list when it is not 1 (`None` for 1 and for a bullet list), at most 999,999,999 (CommonMark reads at most 9 digits).
- Produces, `rezzer_render`: `list_block(ordered: bool, start: Option<u32>, items: &[Vec<Block>], alt: bool, ctx, depth, level) -> String`.

### Steps

- [ ] **Step 1: Write the failing tests.**
  - `model.rs`: `a_list_start_is_left_out_of_the_json_when_it_is_one`; `a_list_starting_at_one_serializes_as_in_0_1_0` (the JSON equals the fixture, an ordered list object copied from a v0.1.0 JSON snapshot found with `git grep` on `v0.1.0:tests/corpus/snapshots`); `no_model_type_forbids_unknown_fields` (the JSON schema of `Document` holds no `"additionalProperties": false`, so a 0.1.0 consumer reads past a field it does not know); `a_list_start_round_trips`.
  - `render.rs`: `an_ordered_list_prints_its_start` (`start: Some(16)`: `16. Alpha`, `17. Beta`); `a_list_not_starting_at_one_after_a_paragraph_has_a_blank_line_before_it`; `a_nested_list_not_starting_at_one_is_apart_from_the_item_line`; `a_list_starting_at_zero_prints_zero`; `three_adjacent_lists_keep_their_starts` (starts 16, 20, 23: the Markdown, read back by the workspace Markdown reader, gives three lists with starts 16, 20 and 23; this is why adjacent lists alternate `.` and `)`: CommonMark joins two adjacent lists with the same delimiter and drops the second start); `a_list_whose_last_number_passes_nine_digits_keeps_every_number` (`start: Some(999_999_999)` with two items: the renderer writes such a list as a bullet list with each item's number as its first text, `- 1000000000. Beta`, so no number is lost).
  - `markdown.rs`: `an_ordered_list_keeps_its_start` (`16. Alpha` reads as `start: Some(16)`, `1. Alpha` as `None`).
- [ ] **Step 2: Run them.** `cargo nextest run -p rezzer-model -p rezzer-render -p rezzer-read-markdown`. Expected: FAIL.
- [ ] **Step 3: Implement.** `list_block` counts in `u64` from `start.unwrap_or(1)`; a blank line before a list with a start other than 1 that follows a paragraph line in the same item (`tight_next`) or directly; the alternation of `.` and `)` stays. The Markdown reader sets `start` from `Tag::List(Some(n))` for `n != 1` (`u32::try_from(n).ok()`).
- [ ] **Step 4: Run** the tests and the corpus test. Expected: PASS, no snapshot changes except Markdown corpus files with such lists (name each).
- [ ] **Step 5: Measure.** Expected wrong: 190; the PDF dumps equal those of `B`.
- [ ] **Step 6: Gate and commit.** `feat(model): give an ordered list its start number and print it`.

---

## Task a8: A1 part 2, the readers keep the list numbers

**The failing real shapes:** bmf-lstbesch-2026 (forms-untagged dev table, 10 facts plus the 3 of B3). The form numbers its lines (numbers like 3, 16 and 20 to 24, some with a point and some with a closing parenthesis). An item that starts with such a number becomes an item of an ordered list with its number cut, and the renderer numbers from 1: a line numbered 16 prints as `1.`, the line numbered 22 prints as `3)` (the third item of a list that starts at 20), lines 23 and 24 print as `1.` and `1)`. Line numbers of a tax form are what an agent cites, so these are wrong values. The same on a tagged read: irs-f6744 (tagged) has 378 ordered lists of one item each, every numbered test question printed as `1.`; its untagged read has 396.

**Path trace:** untagged, `layoutregions::extract::text::list_marker` (`extract/text.rs` line 254) cuts any `N.` or `N)` and gives `TextBlock::Item { ordered, cut, joins }`; `rezzer-read-pdf/src/layout.rs` (line 5625) cuts the marker with `without_marker` and calls `Built::item` (line 4834), which builds the list. Tagged, `layout.rs` (line 6018) runs the same `list_marker` on the `Lbl` of a `Slot::Item`. Neither keeps the number.

**The rule:** a list keeps the number of its first item; the items after it count on by one. Where the numbers of two items in a row do not run on by one, the second starts a new list with its own start. General (engine); the tagged path follows it in `Built::item`.

**The check of this task:** the scorecard view does not see list numbers yet (Task a9), so the A1 facts stay wrong here. The task is proven by its red tests and the read of the changed dumps; the measure guards that nothing else moves.

**Files:**
- Modify: `crates/formats/layoutregions/src/extract/text.rs`, `src/typers/text.rs` (line 309); `crates/readers/rezzer-read-pdf/src/layout.rs` (`Built::item`, its two callers)
- Test: `crates/formats/layoutregions/src/extract/text/tests.rs`, new `crates/readers/rezzer-read-pdf/tests/lists.rs`

**Interfaces:**
- Produces, `layoutregions::extract::text`: `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum ListMark { Bullet, Number(u32) }` with `pub fn runs_on_to(self, next: ListMark) -> bool` (bullet after bullet, `n + 1` after `n`); `pub fn list_marker(text: &str) -> Option<(ListMark, usize)>` (a number of more than 9 digits is no marker); `TextBlock::Item { mark: ListMark, cut: usize, joins: bool }`; `pub fn next_block<R: LineRun>(lines: &[TextLine<'_, R>], i: usize, open_list: Option<ListMark>, cx: &TextCx<'_>) -> (TextBlock, usize)`, `open_list` the mark of the last item of the open list.
- Produces, `Built::item(&mut self, list: Option<usize>, mark: ListMark, runs: Vec<&Run>, cx: &Context<'_>, open: &mut Option<Option<usize>>)`.

### Steps

- [ ] **Step 1: Write the failing tests.**
  - `extract/text/tests.rs`: `a_list_marker_keeps_its_number` (`list_marker("16. Alpha") == Some((ListMark::Number(16), 4))`, `list_marker("22) Beta") == Some((ListMark::Number(22), 4))`, a bullet is `Bullet`); `a_number_of_ten_digits_is_no_list_marker` (`1234567890.` none, `123456789.` a number); `an_item_whose_number_does_not_run_on_starts_a_new_list` (`16.` then `20.` at the list gap: `joins: false`; `16.` then `17.`: `joins: true`).
  - `lists.rs` (MPL header), through the real paths: `numbered_lines_of_a_form_keep_their_numbers` (untagged: `16. Plain wages from abroad`, `20. Quill share`, `21. Ink share`, `22. Other share`: a list with `start: Some(16)` and one with `start: Some(20)`; the Markdown has `16. Plain wages from abroad` and `22. Other share`); `a_tagged_list_label_keeps_its_number` (tagged `L`/`LI`/`Lbl`/`LBody`, builder `tagged_list(items: &[(&str, &str)]) -> Vec<u8>` modelled on `two_cell_tagged_table` in `tests/tables.rs`: `("3.", "Pick a quill")`, `("4.", "Trim the quill")`: one list, `start: Some(3)`); `a_tagged_list_whose_labels_jump_is_two_lists` (`3.` and `7.` in one `L`: starts 3 and 7); `a_tagged_label_with_its_number_in_its_own_span_keeps_it`.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement.** `next_block` joins only when `open_list.is_some_and(|m| m.runs_on_to(mark))` and the gap rule holds. `Built::item` joins the open list only when the last item's number runs on to `mark` (on the tagged path an `L` whose labels jump becomes two lists); a new list gets `ordered` from the mark and `start: Some(n)` for `n != 1`. The tagged path passes the mark of `list_marker` on the `Lbl` (no marker: `Bullet`, unordered as today).
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf` and the corpus test; list each changed snapshot line (a list that now starts at its own number, or a list parted at a jump).
- [ ] **Step 5: Measure.** Expected wrong: 190. Read the changed dumps of bmf-lstbesch-2026 and irs-f6744 (tagged and untagged): their numbered lines print their own numbers.
- [ ] **Step 6: Gate and commit.** `fix(pdf): keep the numbers of a numbered list and part it where they jump`.

---

## Task a9: A1 part 3, the scorecard sees list numbers

**Why:** the view (`doc.rs`, `Block::List`) and the tagged truth (`generate/tagged.rs`, built from the same view) leave the marker out, so no fact can see a wrong list number. B3 (3 facts) is a table fact whose text holds the number while the read holds a list item: it turns missing once the view sees the label.

**The rule:** the first unit of each item of an ordered list carries a label (`"16."`), counted from `start.unwrap_or(1)`. A term matches a unit's text or, when the unit has a label and the term names no line, the label and the text. The tagged truth writes list item facts with their label. A text that starts with 1 to 9 digits, `)` and a space reads the `)` as `.` in `norm` (a list label and a cell that prints `22)` compare alike).

**Files:**
- Modify: `crates/devtools/scorecard/src/doc.rs`, `src/check.rs` (`target`, `holds`), `src/generate/tagged.rs`, `src/text.rs`
- Test: `crates/devtools/scorecard/tests/checks.rs`
- Modify (made again): `tests/scorecard/corpus/*.facts`, `$MEASURE_HOME/truth/forms`

**Interfaces:**
- Produces, `scorecard::doc::Unit`: `pub label: Option<String>` and `pub fn labelled(&self) -> String` (label, a space, text; the text alone without a label). `view.stream` is built from `labelled()`.

### Steps

- [ ] **Step 1: Write the failing tests.** `a_list_item_is_matched_with_and_without_its_number` (a list with `start: Some(16)`, item `Plain wages`: `text: 16. Plain wages` and `text: Plain wages` hold; `text: 1. Plain wages` is `Wrong`); `a_table_text_with_a_number_is_missing_beside_a_list_item` (`row: 1. Period | from - to` on a read with a list item `Period` at start 1 and no table: `Missing`); `a_closing_parenthesis_number_reads_as_a_point` (`norm("22) Ink") == "22. Ink"`); `the_tagged_truth_writes_a_list_item_with_its_number`.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Gate and commit the code:** `feat(scorecard): see the number of a list item`.
- [ ] **Step 5: Make the truth again,** as in "Making the truth again", with its hard check: no `WRONG` or `MISSING` fact line of the a2 baseline vanishes, except a list item fact that gains its number. Keep the old forms truth folder: part 2b's closing task scores the final head against it once as a cross check. Commit the corpus truth: `test(scorecard): want list items with their numbers`.
- [ ] **Step 6: Measure and reasons.** The standard measure (`B` = Task a8) plus the check run (a8's reads with the a8 tool) and the truth run (a8's reads on the old and the new truth). Expected wrong: minus 13 (177 [190]); forms-untagged dev table 23 to 10. Also rescore `sc-<a7>` (the reads before a8) on the new truth once and give its number: it shows the effect of a8 that a9 makes visible.

---

## Expected wrong count after each task of part 2a

| After | Fixes | Wrong |
|---|---|---|
| a1 | port only; v0.1.0 gives the 406 of the investigation | (406 on v0.1.0) |
| a2 | B1 (tightened), B2, B4, B5, C2; C1 truth asks for the marker set apart | 367 |
| a3 | A8 177 | 190 |
| a4 | I3 | 190 |
| a5 | I4 | 190 |
| a6 | M6 | 190 |
| a7 | A1 model and renderer | 190 |
| a8 | A1 readers (seen by red tests and dumps) | 190 |
| a9 | A1 10 + B3 3, on the truth made again | 177 |

Part 2b starts at 180 (measured; the plan said 177 before the a2 ruling that counts three B5 facts as A3 reads): A7 39, A6 33, A5 86, A2 9, A4 5, A3 8.

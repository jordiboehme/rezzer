# PDF Wrong Reads (0.1.1 part 2b) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** take the wrong count of the three-outcome scorecard from 180 (after part 2a; 177 in the first draft, plus the three facts of a2 that the part a ruling counts as A3 reads, so A3 is 8) to 0 by fixing the groups A7, A5, A2, A6, A4 and A3 of the PDF reader, then close 0.1.1 part 2 with a full measure, the docs and the release notes.

**Architecture:** one task per group, each from its real failure and path trace, with the rule in the layout engine. A2 comes before A4 and A3 because their fallbacks use its output (a refused area written as an aligned laid-out block). A3 is traced in a task of its own before its rule is written. Task b8 sets a raised mark apart after a word and a group of marks apart after a number (final review of part a, N1 and N2); it adds no wrong fact and fixes none of the 180, but its generated facts are wrong under today's rule. The last task measures dev and held, reads every changed dump and writes the public text.

**Tech Stack:** as part 2a.

**Spec:** the binding inputs of part 2a (`docs/superpowers/plans/2026-11-15-pdf-wrong-reads-a.md`, section Spec). Part 2b starts after part 2a's Task a9 is done and reviewed.

## Global Constraints

Every line of the Global Constraints of part 2a holds here, word for word (the cargo lock and PATH line, the commit line with the leak check, plain commits, no dashes, invented test words, the git and process bans, no subagents for implementers, the private folders and the one exception for the leak check, the measure folders, form text never quoted, `MODEL_VERSION` 1, the layout engine principles, no new dependency, the public text rules). Part 2a's sections "The measure, the per-fact bar and the reasons", "Making the truth again" and "Gate" are the measure, the bar and the gate of every task here.

**The one named exception to the bar (ruled 2026-11-15):** a held fact may turn missing only when its region becomes a block kept as laid out because the same region holds a wrong fact. Each such fact goes into an allow file `$MEASURE_HOME/allow-<task>.tsv` (set, file, fact text, reason) given to `scorecard bar --allow`, one line per fact, and into the task report. It covers Tasks b3, b5 and b7, not b4. Nothing else may drop.

**Where a rule falls short:** b3, b5 and b7 reach wrong 0 with the output change their task names (the text kept as laid out, aligned, with a note) when their rule does not fire. b4 has no such output change (prose columns in one fence would be a worse read): if facts stay wrong after its narrowed rule, the task stops at a clean commit and reports them with their trace, and the controller rules with that evidence in hand.

## Review Focus

1. A real table with a drawn rule after every second record and titles of one line stays cut into its rows; with two-line titles in two columns it reads as one row of two records, each value in its column and in order, and the docs say so (tests in Task b2).
2. Prose beside a refused table candidate, and prose in columns refused for prose reasons, stays paragraphs; a refused grid with cells of several lines beside cells of one line is written aligned (tests in Task b3).
3. A page that really reads in bands past a figure across both columns, with both columns breaking inside sentences: band order stays (tests in Task b4).
4. A column of labels beside their values, a column of line numbers and the first column of a table without rules are no margin column (tests in Task b5).
5. A table with a narrow empty data column but no gutter through its header stays one table (tests in Task b7).

---

## Task b1: A7, a date beside the name stays out of the address

**The failing real shape:** generated held text, 39 facts, shape "letter head with the date beside the name" (pinned in `known.rs`: two entries, `Cause::Carry`, "the address test works on whole layout lines, so a date line on the baseline of the recipient's name keeps the name out of the address paragraph"). The read holds the name, the date label and date, the street and the town as one block: the date pair is inside the address. Letters with the date on the name's line are common, so this is likely on real files, though no set has one.

**Path trace:** `layoutregions::extract::text::name_over_address<R: LineRun>(lines: &[TextLine<'_, R>], i: usize, j: usize) -> Option<usize>` (`extract/text.rs` line 453) and `address_shaped(lines: &[&str]) -> bool` (line 1013) test whole layout lines; the date pieces on the name's baseline join the name's line. Confirm with `trace_shape` on the base variant.

**The rule (engine):** the address test works on the pieces of a line. A piece of the first line that stands apart from the name by more than the line's own piece gap (the engine's `PIECE_GAP` share of the text size) and starts right of the right edge of every other line of the block is no part of the address: it is left out and read as its own block (here a label and value). Support: the right edge is the largest right end of the address lines under the name, so the test needs at least two such lines. New helper `fn far_piece<R: LineRun>(line: &TextLine<'_, R>, right_edge: f32) -> Option<usize>` (the index of the first run of the far piece) in `extract/text.rs`.

**Files:**
- Modify: `crates/formats/layoutregions/src/extract/text.rs` (and the reader call that builds the address paragraph, if the trace shows the cut happens there)
- Test: `crates/formats/layoutregions/src/extract/text/tests.rs`, `crates/readers/rezzer-read-pdf/tests/variants/known.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `a_piece_far_right_of_the_name_is_no_part_of_the_address` (lines `Alma Quint` with `Day 01.02.2026` far right on its baseline, `Lane 1`, `12345 Townly`: the address holds three lines without `Day`, and `Day 01.02.2026` is a block of its own); `a_second_word_of_the_name_at_a_word_gap_stays`; `a_far_piece_with_no_address_under_it_stays_on_its_line`. The gap test moves both ways: the far piece just under the piece gap stays, just over it goes.
- [ ] **Step 2: Run them.** `cargo nextest run -p layoutregions`. Expected: the first FAILS, the others PASS.
- [ ] **Step 3: Implement the rule.**
- [ ] **Step 4: Unpin.** Remove the first `known.rs` entry of the shape; the two-page entry keeps `Inv::Role` only (its cause is the legend taken as a footer) and loses `Inv::Paragraph`. `cargo nextest run -p rezzer-read-pdf --test variants` PASS; metamorphic pins of the shape only go down.
- [ ] **Step 5: Measure.** Expected wrong: minus 39 (141 [180]); generated held text 0. Every fact the bar prints gets its reason.
- [ ] **Step 6: Gate and commit.** `fix(layout): leave a piece far right of the name out of the address`.

---

## Task b2: A5, a drawn row of one record stays one row

**The failing real shape:** generated dev table, 86 facts (43 variants, 2 row facts each), shape "an item beside net over gross amounts under titles of two lines" (`item_beside_net_over_gross`, `tests/variants/classes.rs` about line 512; pinned in `known.rs`, `Cause::Class("after 0.1.0")`, "band cut of the ruled reader"). The item column has a title of one line, the two amount columns titles of two lines. Each drawn band holds the item with its net amounts and, on the second line, its article number with the gross amounts. The read makes two rows per band; the second reads like an item of its own.

**Path trace:** `layoutregions::extract::table::ruled::anchor_rows<R: LineRun>(runs: &[R], within: &[usize], head: usize, cells: &Squares<'_>, row_at: &dyn Fn(f32) -> usize, cell_at: &dyn Fn(f32, f32) -> (usize, usize)) -> Vec<Vec<f32>>` (`ruled.rs` line 1267): every band counts as two records (`records` 2 of `texted` 2), so every band is cut at its lines.

**The rule (engine, a support count over the columns):** a drawn band is one record, its lines kept as `<br>` in each cell, when at least two columns have a title of `k` lines (`k >= 2`, from the table), every such column holds `k` lines in every body band, and every column with a title of one line holds 1 to `k` lines in each band. One column of evidence is not enough. Without it the cut stays as today. This is the AGENTS output rule "keep cell lines as `<br>` unless a wrap is proven" turned to the case where the titles prove that the lines belong together. The constant 2 (columns of evidence) gets its reason in a comment (one multi-line title is often a long title that wraps; two that agree on `k` are a layout choice) and a both-way test.

**A limit, stated:** a real table with a drawn rule after every second record and two-line titles in two columns reads as one row of two records after the fix. Each value stays in its column and in order (`<br>`), no value goes to another item. A test documents it and the docs say it (Task b10).

**Files:**
- Modify: `crates/formats/layoutregions/src/extract/table/ruled.rs` (`fn titles_prove_records(heads: &[usize], lines_per_band: &[Vec<usize>]) -> Option<usize>`, the `k` when the support holds)
- Test: the `ruled.rs` unit tests, `crates/readers/rezzer-read-pdf/tests/variants/known.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `titles_of_one_two_two_lines_keep_bands_of_two_lines_whole` (the shape's own pattern: titles of 1, 2 and 2 lines over bands of two lines: one row per band, cells `100,00<br>119,00`; the red test, through `anchor_rows`); `one_two_line_title_among_one_line_titles_keeps_the_cut` (support 1); `two_columns_of_evidence_hold_and_one_does_not` (both ways); `titles_of_one_line_keep_the_cut`; `titles_of_two_lines_over_bands_of_three_keep_the_cut`; `a_rule_after_every_second_record_with_two_line_titles_reads_as_one_row` (the limit: one row, every value in its column and in order).
- [ ] **Step 2: Run them.** Expected: the first and the support tests FAIL, the cut tests PASS.
- [ ] **Step 3: Implement the rule.**
- [ ] **Step 4: Unpin.** Remove the `known.rs` entry of the shape and any metamorphic line it frees. `cargo nextest run -p rezzer-read-pdf --test variants --test tables` PASS.
- [ ] **Step 5: Measure.** Expected wrong: minus 86 (55 [141]); generated dev table 0. Read every corpus and forms table whose rows changed.
- [ ] **Step 6: Gate and commit.** `fix(layout): keep a drawn row whole when two column titles have as many lines`.

---

## Task b3: A2, a table that is not rebuilt is kept as laid out, aligned

**The failing real shapes:** 9 facts: corpus-untagged dev table 3 (irs-f1040-2025 page 1), forms-untagged dev table 5 (irs-f6744 page 107), forms-untagged held table 1 (dol-wh347 page 2). The lines of a cell of two or three lines are interleaved with the lines of the cells beside it, and values stand apart from their columns.
- irs-f1040-2025 page 1: a grid of dependents whose header cells have three lines beside cells of one line. Today the whole grid is one paragraph: the first line of the wide header cell, then the short cells of that line, then the rest of the header cell.
- irs-f6744 page 107: a sample statement with a row of field titles of two lines over one row of values. Today the first lines of all titles, then their second lines, then some values on a line and the amounts as paragraphs of their own.
- dol-wh347 page 2: the header row of a worker table with titles of two and three lines; their lines are interleaved the same way.

**Path trace (from the notes in the dumps, confirm per file):** irs-f1040-2025 page 1 and dol-wh347 page 2 carry the note of a drawn grid not read as a table (it has more than 15 columns, "its text is read without the grid"); irs-f6744 page 107 carries the note of a row of fields not read as labels and values ("their text is read as it stands"). In each case the refused runs go to the text typer as paragraphs (`layout/decide.rs` line 216: "Text a reader refused is `Unsure` with the refusal as its signal"). The "Possible table not rebuilt" note (`layout.rs` line 2588, `Placed::Unsure`) is a fourth family of the same kind; it gets the same rule where the evidence below holds. Trace each of the three files to its refusal and to where its runs go before the fix.

**The rule (evidence):** the runs of a refused table candidate (exactly the runs it claimed) are kept as laid out only when the candidate shows the failing shape itself, counted from its own rows: at least one row band holds a cell of several lines beside a cell of one line. A candidate refused for prose reasons (its text runs on from row to row like prose, its columns are not clean) keeps its paragraphs. Runs outside the candidate are never taken. In the forms-untagged reads alone some 200 refusal notes stand, so the rule must stay this narrow: the task report lists every region that changed kind (file, page, refusal family); more than 10 over all sets is a finding to report before the commit.

**The rule (output):** the kept runs become one `Block::Spatial` per text line of the candidate (not per row band), each after the first a further row of the one before (`SpatialGrid { col, joins: true }` at the same page grid column), so `spatial_runs` makes them one run and the renderer writes them as one aligned fenced block: a header cell of three lines stands in one column of characters, each value under its title. So a candidate of one row band (a refused header row with empty body cells, as on dol-wh347 page 2, or a refused row of fields) is a run too, as soon as its tallest cell has two lines. A candidate of a single text line is a run of one block: allowed for this case only; `spatial_runs` stays as it is for every other block, the reader marks such a block with its grid and the stacks treat it as a run (one line needs no fence: its pieces print in order with their gaps). The refusal note stays, with "its text is kept as laid out" in place of "read without the grid", "read as it stands" or "stays paragraphs".

**This is a fallback, by design:** the honest answer for a grid the finders cannot rebuild is the text in its columns, not a guessed table. Wrong goes to 0; these facts become missing, held does not rise.

**The check part (it may only stop a loss):** in `doc.rs`, each run of `spatial_runs` gives its column stacks, on the run's common grid: a stack is a chain of pieces on consecutive lines whose character columns overlap. A term stands in a stack only as a run of whole consecutive pieces of that stack that starts at the top piece of a cell (a piece with no piece above it in its column, or after a gap larger than the run's row pitch). `lost()` is false for such a term, and `not_held` gives `Missing` for a `Text` fact that stands so. A stack never makes a fact `Held`, and gives no cell, row or pair.

**Files:**
- Modify: `crates/readers/rezzer-read-pdf/src/layout.rs`, `src/layout/decide.rs` and the refusal sites the trace names (in `crates/formats/layoutregions/src/extract/table/` where an engine refusal decides where the runs go): `fn kept_as_laid_out(candidate_rows: &[Vec<CellLines>]) -> bool` (the evidence) in the engine
- Modify: `crates/devtools/scorecard/src/doc.rs` (`View::stacks: Vec<Stack>`, `pub struct Stack { pub pieces: Vec<String>, pub tops: Vec<bool> }`), `src/check.rs`
- Test: `crates/readers/rezzer-read-pdf/tests/tables.rs`, `crates/rezzer-render/tests/render.rs`, `crates/devtools/scorecard/tests/checks.rs`

### Steps

- [ ] **Step 1: Write the failing tests.**
  - `tables.rs`, each first asserting its refusal family so it goes the real path: `a_wide_grid_with_tall_header_cells_is_kept_as_laid_out` (a drawn grid of 16 columns, a header cell of three lines beside cells of one line: a run of `Spatial` blocks, the note says kept as laid out, no paragraph glues a header line to the cells beside it); `a_row_of_fields_with_two_line_titles_is_kept_as_laid_out` (one style, titles of two lines over one row of values); `prose_beside_a_refused_grid_stays_paragraphs`; `a_block_refused_as_prose_keeps_its_paragraphs`; `a_refused_grid_of_one_line_cells_keeps_its_paragraphs` (no tall cell: the evidence moves both ways with `a_refused_grid_with_one_tall_cell_is_kept_as_laid_out`).
  - `render.rs`: `a_kept_grid_prints_aligned` (the run above as Markdown: one fenced block, the three header lines in one column of characters, each value under its title).
  - `tables.rs`: `a_refused_header_row_of_one_band_prints_aligned` (the dol-wh347 page 2 shape in invented words: a drawn header row of many columns, titles of two and three lines, body cells empty, refused: one aligned run, each title's lines in one column of characters, and the stacks hold each title).
  - `checks.rs`: `a_cell_text_down_one_stack_is_missing_not_lost` (`text: Mark if kept by you` over three lines of a stack beside pieces `(a) Aye`: `Missing`); `a_stack_never_makes_a_fact_held`; `a_term_must_start_at_the_top_of_a_cell` (a term that starts in the middle of a stack stays lost: `Wrong`); `a_row_over_a_laid_out_run_is_missing`.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement** the evidence, the output and the stacks.
- [ ] **Step 4: Run** `cargo nextest run -p rezzer-read-pdf -p rezzer-render -p layoutregions -p scorecard` and the corpus test. Every changed snapshot is a refused grid now kept as laid out, or the new note wording; list each with its file and page.
- [ ] **Step 5: Measure, reasons and the allow list.** The standard measure (`B` = Task b2) and the check run (this task's reads with the b2 tool: the 9 facts stay `WRONG` there; every fact that moves only with the new tool is the check's share, listed). Expected wrong: minus 9 (46 [55]); corpus-untagged dev table 0, forms-untagged dev table 8 (A3 only), forms-untagged held table 0. Read by eye the untagged `bmf-lstbesch-2026` item of the form's line 23: its number is right since part a, but its text runs from the label into the second sub-row while the first sub-row stands apart (final review of part a, M8); say in the report whether the A2 rule parts it. A fact that was held in a paragraph of a changed region and is now missing goes into the allow file under the named exception, one line each; any other drop blocks.
- [ ] **Step 6: Gate and commit.** `fix(pdf): keep a refused table with tall cells as laid out and aligned`.

---

## Task b4: A6, a column flows on past a frame

**The failing real shape:** generated dev order, 33 facts, shape "a column flowing past a framed figure" (pinned in `known.rs` with `Cause::BandOrder`). A word of the left column is cut by a hyphen over the frame; the read puts the first line of the right column and the picture note between the two halves of that word.

**Path trace (known.rs, part 2b-1 of Task 31c, `REZZER_DEBUG_CUT`):** the frame's top and bottom are rules across the region, which end the bands in `layoutregions::segment::cut`; the gutter parts the band over the frame into its two columns, and the band under it is read after both. The line over the frame is the shortest of its column; only its hyphen says it goes on. The existing test `columns_past_a_framed_figure_across_them_read_in_bands` (`tests/text.rs`) holds the band order of a real report page and says text evidence may decide column flow: its three cases are the guards of this task.

**The rule (engine, contrast evidence):** the left part over the frame has two candidates to go on in: the first line of the right part over the frame (band flow) and the first line of the left part under the frame (column flow). Column flow needs all of:
- the last line of the left part over the frame ends inside a word or sentence;
- the first line of the left part under it (its left edge within the spread of that column's own left edges) starts with a small letter;
- the band candidate is ruled out: the right part over the frame starts with a capital or a digit, or it ends a sentence while the left line under starts small (so that line cannot go on from it).

When both candidates fit, the evidence is a tie: the band order of today stays, an `uncertain` note names it on the page, and a fact it gets wrong stays counted against the bar.

**Two tiers:** tier 1 takes "inside a word" only as a hyphen right after a letter; it covers all 33 facts of the shape. Tier 2 adds "inside a sentence" (a letter or a comma at the end). Tier 2 is dropped first if any corpus or forms read moves for the worse.

**The full order:** left over, left under, right over, right under, then the frame's content (its picture and note) after the columns it parts. A test asserts that no sentence of either column holds the frame's content.

**If tier 1 moves a right read:** with the contrast evidence tier 1 fires only when the band candidate is ruled out, so a right read it moves is a trace: narrow tier 1 from that trace (the sign the moved page lacks, stated in the engine with its test), measure again. No output change and no check rule stands in for the rule here: two prose columns written as one fence would read line by line across both columns, a worse read than the band order. If facts still stay wrong, the task stops at a clean commit (the narrowed rule, green, the bar held) and reports each fact that stays wrong with its trace; the controller rules then, with that evidence.

**Files:**
- Modify: `crates/formats/layoutregions/src/segment/cut.rs` (`fn column_flows_past(over_left: &[Line], over_right: &[Line], under_left: &[Line]) -> Flow` with `enum Flow { Column, Band, Tie }`)
- Test: the cut tests of `crates/formats/layoutregions`, `crates/readers/rezzer-read-pdf/tests/text.rs`, `tests/variants/known.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `a_column_goes_on_past_a_frame_after_a_hyphen` (left over ends `Bran-`, right over starts `Then`, left under starts `dle went on`: column flow); `a_band_page_with_both_columns_inside_sentences_keeps_the_band_order` (left over ends `the quill and`, right over starts `went on`, left under starts `the ink`: the band candidate fits: a tie, band order, a note); `a_tie_keeps_the_band_order_with_a_note`; `a_suspended_hyphen_moves_order_only` (`quill- and`: nothing joined); `a_dash_item_under_a_frame_is_no_continuation`; `a_sentence_end_over_a_frame_keeps_the_band_order`; `the_frame_content_stands_after_the_columns_it_parts` (no sentence of either column holds the picture note); and the three cases of `columns_past_a_framed_figure_across_them_read_in_bands` stay green.
- [ ] **Step 2: Run them.** Expected: the first and the frame content test FAIL, the others PASS.
- [ ] **Step 3: Implement tier 1, measure, then tier 2.**
- [ ] **Step 4: Unpin.** Remove the `known.rs` entry of "a column flowing past a framed figure" and the metamorphic lines of the shape that hold now. `cargo nextest run -p rezzer-read-pdf --test variants --test metamorphic --test text` and `cargo nextest run -p layoutregions` PASS.
- [ ] **Step 5: Measure.** Expected wrong: minus 33 (13 [46]); generated dev order 0. Say which tier is kept and why. The allow file does not apply to this task: no held fact may drop.
- [ ] **Step 6: Gate and commit.** `fix(layout): read a column on past a frame when the band order is ruled out`.

---

## Task b5: A4, a margin column across bands is one block

**The failing real shape:** corpus-untagged dev text, 5 facts, irs-f1040-2025 page 2. A narrow margin box at the left edge (a note on amounts by filing status) runs beside numbered form lines with check-box pictures. It is cut at every band of pictures; each piece ends in another block: a list item, a laid-out block that glues the next piece to a form line, and an amount of the note on the line of a form line, apart from its label, with a picture note between. Three notes in the box are cut this way.

**Path trace:** the page is read in bands at the picture regions (several "kept as laid out" regions on page 2); the narrow left column runs across the bands (`layoutregions::segment::cut`, the band cut at pictures). Confirm with `REZZER_DEBUG_CUT` on the stripped file in `~/.cache/rezzer-measure-wrong/sc/stripped/corpus/`.

**The rule (engine, before the band cut):** a column at the left or right edge of a region is taken out as one segment before the bands are cut when all hold:
- its lines run across two or more bands;
- a gutter parts it from the rest that is empty on most of its lines (the share of lines the cut already asks of a gutter, from the region's own lines);
- it has its own line grid: most of its lines share no baseline with a line right of the gutter (its own pitch or its own size cluster, both from the page);
- it is narrow against the region (a share of the region's width, from the page's own column widths).

It is typed on its own; when no type is clear, it is one aligned laid-out block (Task b3's output), never pieces glued to the line items beside it. The column of labels beside their values, a column of line numbers and the first column of a table without rules share their baselines with the text right of them, so the baseline support keeps them in their bands.

**Files:**
- Modify: `crates/formats/layoutregions/src/segment/cut.rs` (`fn margin_column(lines: &[Line], bands: &[Band], gutter: Gutter) -> Option<Vec<usize>>`)
- Test: the segment tests of `crates/formats/layoutregions`, `crates/readers/rezzer-read-pdf/tests/text.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `a_margin_column_across_picture_bands_is_one_block` (a narrow left column of five lines `Quill note for`, `- Plain or`, `Ink kept apart,`, `$1,234`, `- Head of shelf,` on its own pitch, beside numbered form lines with check-box pictures in three bands: the column stands in one block in its own order, and no form line block holds `apart,` or `$1,234`); `a_label_column_beside_its_values_is_not_taken_out`; `a_column_of_line_numbers_is_not_taken_out`; `a_margin_column_in_one_band_reads_as_today`; `lines_that_cross_the_gutter_keep_the_band_cut`. The baseline support moves both ways: most lines on their own baselines is a margin column, most lines sharing a baseline is not.
- [ ] **Step 2: Run them.** Expected: the first FAILS, the guards PASS.
- [ ] **Step 3: Implement the rule.**
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf` and the metamorphic tests; pins only go down.
- [ ] **Step 5: Measure.** Expected wrong: minus 5 (8 [13]); corpus-untagged dev text 0. A held fact of the column that turns missing because the column became a laid-out block goes into the allow file under the named exception, one line each.
- [ ] **Step 6: Gate and commit.** `fix(layout): read a margin column with its own lines across bands as one block`.

---

## Task b6: A3, trace the answer sheet (read only)

**The failing real shape:** forms-untagged dev table, irs-f6744 page 8, 5 facts (2 found by the B1 rule of part 2a as well, 3 kept visible by its row condition). An answer sheet with three test columns side by side, each under a header of up to three lines, each with numbered answers and score lines at its foot, is read as one table. The three header lines of one column become three rows, and the row of its last line also holds the first answer of the next column; a total of one test shares a row with the title of another; score lines share rows with texts of other columns. A second copy of the sheet later in the file reads them as clean two-cell tables.

**What this task does (half a day, no code change, no commit):** with `REZZER_DEBUG_CUT`, the engine report of `region-report` and the dump of the stripped file, find and write into the task report:
- which finder builds the table (function, file, line) and on which evidence;
- why the gutters between the test columns do not part it (the gutter's support per row, header rows included);
- every fact of page 8 the merged table holds today and every one it gets wrong, by fact line number;
- the same for the second copy, as the measure of a right read;
- which rule of Task b7's draft below fits the trace, or the rule the trace asks for instead.

The controller has the report reviewed before Task b7 starts.

---

## Task b7: A3, the columns of an answer sheet are not one table

**Draft rule (Task b6 confirms or replaces it; the reviewed version is binding):** two kinds of evidence against one grid, each a refusal with a reason, in the finder Task b6 names:
1. a column gutter that is empty in every row of the candidate, header rows included, with a header of its own on each side, parts the candidate into tables side by side, each then checked as a table on its own;
2. a header cell of several lines that shares a row with a data cell is a sign of a wrong grid: the candidate is refused and goes Task b3's way (aligned, kept as laid out, with its note).

**Fallback, stated:** the split into three tables is the goal. Where only evidence 2 holds, the honest answer is the laid-out block: the 8 facts become missing, and a fact the merged table held that turns missing goes into the allow file under the named exception. If neither rule can be made to fire on the trace, the output change that still reaches 0 is to write the whole answer-sheet region as an aligned laid-out run with a note that its columns could not be parted.

**Files:**
- Modify: the finder Task b6 names, in `crates/formats/layoutregions/src/extract/table/`
- Test: its unit tests, `crates/readers/rezzer-read-pdf/tests/tables.rs`

### Steps

- [ ] **Step 1: Write the failing tests.** `three_test_columns_with_their_own_headers_are_three_tables` (three columns of numbered answers in invented words, each under a header of two or three lines, with `Passing mark:` and `Total asked:` lines at its foot: three tables, and every `Passing mark:` row holds only its own value; through the reader, so it also asserts the three facts B1 kept visible: no row holds a score label with a text of another column); `a_header_of_three_lines_sharing_a_row_with_data_refuses_the_grid`; `one_table_with_a_narrow_empty_column_stays_one_table` (an empty column in the data but not through the header is no gutter).
- [ ] **Step 2: Run them.** Expected: the first two FAIL.
- [ ] **Step 3: Implement the reviewed rule.**
- [ ] **Step 4: Run** `cargo nextest run -p layoutregions -p rezzer-read-pdf` and the corpus test; list each table that split or turned laid out.
- [ ] **Step 5: Measure.** Expected wrong: minus 8 (0 [8]). The dump of page 8 shows no row with texts of two test columns. The watch (`watch-a3.tsv`) breaks on every watched fact that leaves its baseline, also on a fix: once the red tests and the read by eye close a fact, write its new baseline into a new watch file with the reason, on purpose, and run the bar with that file; never drop the watch.
- [ ] **Step 6: Gate and commit.** `fix(layout): part an answer sheet at the gutters of its test columns`.

---

## Task b8: Raised marks after words and marker groups

**The failing real shape (final review of part a, N1 and N2):** a raised mark that is read into the word or number before it. Owner ruling 2026-11-15: a glued raised marker is a wrong read (as `Stkl1` in part a). Part a sets a raised digit or star apart after a number in any line (`100 1`) and after a label in a cell or a pair value (`Tally 1`), and joins raised cents to their price (`12,50`). Two shapes are still glued:
- after a word of letters only in running text, a heading or a list item: `Tally` with a raised `1` reads `Tally1`, with a raised `*` reads `Tally*`;
- a group of marks after a number, in any line: `2019` with a raised `123` reads `2019123`, with a raised `1,2` reads `20191,2`, with a raised `1-3` reads `20191-3` (another number, the same fault as `1001`). Note numbers past 99 are common in long reports, and `1,2` or `1-3` is the usual form of grouped references.

No set holds a fact of either shape today, so the wrong count does not move; the generated facts of this task make them visible.

**Path trace:** `layoutregions::line::apart<R: LineRun>(before: Option<&R>, r: &R, ink_end: f32) -> bool` (`line.rs`) asks `crate::extract::pairs::set_apart` only when the run before ends in a digit (or a digit and its point or comma), so after a word the raised run joins it. `pairs::raised` takes at most two characters of letters, digits or stars, and `pairs::set_apart` only digits and stars: a group of three digits or one with `,` or `-` is no raised run at all and joins. The legend's `file/legend.rs` `digits` takes one or two digits as a reference. Confirm with a probe of `line::text_line` and `trace_shape` on the base variant of the new shape.

**The rule (engine, an output change, not a new cue):** a raised digit, star or marker group after a word of letters only or after a number is a marker and is written apart after one space, as a marker in a cell is since part a (`Tally 1`, `Tally *`, `2019 123`, `2019 1,2`, `2019 1-3`). A marker group is a raised run of digits, or of digits parted by `,`, `-` or U+2013 with a digit at each end (grouped references are often set with that dash). The size and rise test of `raised` stays as it is; only the text it accepts grows to the marker groups, in `raised` and `set_apart` alike. A note run (a reference the page's legend explains) stays a footnote reference, as today. Guards, each one a rule with a reason in a comment:
- units: a raised `2` or `3` after a unit word (`m2`, `cm3`, `km2`) or after the last part of a compound unit (`kg/m3`, `N/mm2`, `m/s2`) stays with it (`UNIT_WORDS`, `COMPOUND_UNIT_WORDS`; `in` stays left out on purpose);
- exponents: a raised run that opens with a minus (`-6`, also U+2212) is an exponent and stays with its number (`10-6` as today, never set apart); a raised digit after a word of one letter is a power of a name (`x2`, `n3`) and stays; `10` with a raised `6` keeps today's read `10 6` (pinned in part a, fix round 2: a power after a number is not told from a marker, a named limit);
- ordinals: raised letters after a number stay (`21st`), raised letters are never a marker;
- chemical formulas written with raised charges: a raised run that ends in `+` or `-` (also U+2212) is a charge and stays with its word (`Ca2+`, `Fe3+`, `O2-`);
- prices: raised cents after a number and its point or comma join it (`12,50`, part a fix round 2) unless the legend names them;
- a word that ends in a point (`mtl.`) is no word of letters only: the rule does not reach it and its pin (`mtl.1` with no legend) stays; a set that shows one is a finding for the controller, with its trace.

**Files:**
- Modify: `crates/formats/layoutregions/src/line.rs`, `crates/formats/layoutregions/src/extract/pairs.rs`
- Test: `crates/formats/layoutregions/src/extract/pairs/tests.rs`, `crates/readers/rezzer-read-pdf/tests/raised_markers.rs`, `crates/readers/rezzer-read-pdf/tests/variants/docs.rs`, `crates/readers/rezzer-read-pdf/tests/variants/known.rs`, `crates/readers/rezzer-read-pdf/tests/variants/metamorphic.rs`

### Steps

- [ ] **Step 1: Add the generated shape with a pin.** A new docs shape "raised marks after words and marker groups": prose lines with a raised `1` after a word of letters only, a raised star after a word, a year with a raised `123`, with a raised `1,2` and with a raised `1-3`, and in other lines each guard (`9 m2`, `cm3`, `km2`, `kg/m3`, `x2`, `10` with a raised `-6`, `21st`, `Ca2+`, `12,50`). Its facts (paragraph text and order) want the marks apart and the guards joined. Commit it with a `known.rs` pin of what it breaks under today's rule and name the broken facts; generated region counts move by the regions of the new shape only. Measure this commit on its own (`B` = Task b7): the wrong count rises by the new shape's facts that today's rule gets wrong (each named), and the bar breaks only on the named new facts and on "has a read on one side only" for each variant file of the new shape (as the shape of part a did in its final fix). Commit: `test(pdf): add a generated page with raised marks after words and marker groups`.
- [ ] **Step 2: Write the failing tests.** Unit (`pairs/tests.rs`, through `line::text_line` and `markers_apart`): `a_raised_marker_after_a_word_reads_apart` (`Tally 1`, `Tally *`, and `in` with a raised `2` reads `in 2`), `a_marker_group_after_a_number_reads_apart` (`2019 123`, `2019 1,2`, `2019 1-3`) and after a word (`Tally 1,2`). Guards, each both ways: `a_raised_power_after_a_unit_stays` (`m2`, `cm3`, `km2`, `kg/m3`, `N/mm2`, `m/s2` stay; `s2` alone and `in2` apart); `a_raised_exponent_stays` (`10-6` and `10−6` stay, `x2` stays, `xy` with a raised `2` apart, `10 6` as pinned); `a_raised_ordinal_stays` (`21st`, `2nd`); `a_raised_charge_stays` (`Ca2+`, `Fe3+`, `O2-` stay, `Ca` with a raised `2` apart); the cents of part a stay (`12,50`). Reader tests in `raised_markers.rs` for a paragraph, a heading and a list item with a marker after a word, a page whose legend explains a marker after a word (a footnote reference, as today) and a page with `1,2` after a number.
- [ ] **Step 3: Run them.** `cargo nextest run -p layoutregions -p rezzer-read-pdf --test raised_markers`. Expected: the mark and group tests FAIL with the glued read, the guards PASS.
- [ ] **Step 4: Implement the rule.** Each new constant (the one-letter name, the signs of a charge) gets its reason in a comment and a test that moves it both ways.
- [ ] **Step 5: Unpin.** Remove the `known.rs` pin of the new shape. Add the shape to `metamorphic.rs` with a text test over all transforms (as `a_marker_after_a_number_stays_apart_under_every_change`): every mark apart and every guard joined under each change; metamorphic pins only go down. `cargo nextest run -p rezzer-read-pdf --test variants` PASS.
- [ ] **Step 6: Measure.** `B` = the Step 1 commit. Expected wrong: back to 0 (the count of Step 1 [0 before Step 1]); the new shape's facts move from wrong to held, each named, and nothing else moves. Read every changed corpus and forms dump: a marker after a word that now stands apart is better; any changed read of a unit, an exponent, an ordinal, a charge or a price blocks.
- [ ] **Step 7: Gate and commit.** `fix(layout): write a raised mark apart after a word and a group of marks apart after a number`.

---

## Task b9: A date pair on its own row stays out of a heading

**The failing shape (review of Task b1, M4):** the sibling of the letter head of Task b1. A date label with its date in bold 9 stands on its own row at the right of the head, over the name; the name, street and town are under it at the left; a bold 9 title line stands under the address. The read joins the date pair and the title line into one `Heading` (engine probe T2 of the review, through `segment_page_drawn` and `type_page` with a 7 point body). The same read on base `62fa0b30` and on the Task b1 head: it is not Task b1's rule. A date pair inside a heading is a wrong read (the pair is no title, and the title gains a date). No set holds a fact of the shape today, so the wrong count does not move; the generated facts of this task make it visible.

**Path trace (first, before any rule):** probe the T2 shape with `trace_shape` (a new docs shape) and with the engine helper `decided_over` of `tests/typers.rs`: name the step that puts the date runs and the title runs into one segment (the cut, the style steps or the walk) and the typer that reads the segment as one heading. The rule is chosen from that trace; this plan names none.

**Files:**
- Test: `crates/readers/rezzer-read-pdf/tests/variants/docs.rs` (the new shape), `crates/readers/rezzer-read-pdf/tests/variants/known.rs`, `crates/formats/layoutregions/tests/typers.rs`
- Modify: the files the trace names, in `crates/formats/layoutregions`

### Steps

- [ ] **Step 1: Add the generated shape with a pin.** A new docs shape "letter head with a bold date pair over the name": the T2 layout (date pair in bold 9 on its own row far right over the name, name, street and town under it, a bold 9 title line under the address, a 7 point body). Its facts want the title as the only heading text, the date pair as a pair of its own and the address as one paragraph. Commit it with a `known.rs` pin of what it breaks today, measure it on its own as Task b8 Step 1 does (the wrong count rises by the new shape's facts, each named). Commit: `test(pdf): add a generated letter head with a bold date pair over the name`.
- [ ] **Step 2: Trace.** As above; the trace goes into the task report before the rule.
- [ ] **Step 3: Write the failing test.** `a_bold_date_pair_over_the_name_stays_out_of_the_title` in `tests/typers.rs` with the T2 shape: the date pair is in no region with the title line. It must fail on the path the trace names.
- [ ] **Step 4: Implement the rule** in the engine, with every new constant's reason and both-way test.
- [ ] **Step 5: Unpin and measure.** Remove the pin; `B` = the Step 1 commit; expected wrong back to the count before Step 1, the new facts wrong to held, nothing else moves.
- [ ] **Step 6: Gate and commit.** `fix(layout): keep a date pair on its own row out of a heading`.

---

## Task b10: Close: full measure, remaining pins, docs, release notes, full gate

**Files:**
- Modify: `docs/formats/pdf.md`, `release-notes/v0.1.1.md`, `crates/devtools/scorecard/README.md` (the bar, the rescore tool, the label view and the stacks, if not described yet)

### Steps

- [ ] **Step 1: Full measure.** `scripts/measure/scorecard.sh` on the head and `rescore.sh` of `sc-P1` with the head's tool and truth; `scorecard bar` between them with the allow files of b3, b5 and b7. `wrong` is 0 in every set, half and class. Write the table of passed, missing and wrong per set, half and class, before and after, and say per group (A1 to A8) where its facts went. Name any gain on dev with a loss on held.
- [ ] **Step 1b: Make every truth again with the final tool** (final review of part a, I2): `truth.sh` today does not give the truth in use for `irs-f6744`, `irs-f941`, `bmf-lstbesch-2026` and the repo file `irs-f1040-2025`. Make the corpus and forms truths again with the head's tool into new folders (never delete a truth folder), score the head on them and name every verdict that moves. The three text facts of `irs-f6744` that the a2 lead rule brought into the sample read wrong only because the check counts the reader's "possible table not rebuilt" notice paragraph as text between the parts of a split text (traced in the part a final fix); fix that in the check (a notice is no text of the file) with a red test, or name them. The measure of the code set sees no region kind (M4): add a fact for the kind of a block or one public file with code under a free license in its held half.
- [ ] **Step 2: Cross check on the old truth.** Rescore the head's reads on the forms truth kept before part 2a's Task a9 (`$MEASURE_HOME/truth/forms-<before a9>`) and the corpus truth of `A2C`: list every fact that is wrong there and say why (a list number the old truth did not have is expected; anything else is a finding).
- [ ] **Step 3: Read every changed dump** between `sc-P1` and the head: name each file and variant and say in one line what changed (better, the same, or the named fallback of a task), in neutral words. Check the A3 facts of irs-f6744 page 8 by eye.
- [ ] **Step 4: The pins that stay.** List every entry left in `tests/variants/known.rs` and in the `KNOWN` lists of `tests/form_fields/main.rs`, one line each on why it is no wrong read by the AGENTS definition (every text kept once and in order, no value in a wrong row or pair, a named loss). An entry that is a wrong read by that definition is a finding: report it; the claim "no known wrong read" does not hold while it stands.
- [ ] **Step 5: docs/formats/pdf.md.** In plain words: a numbered list keeps the numbers the page prints, a list starts again where the numbers jump, and two lists side by side use `.` and `)` so Markdown keeps them apart; a raised number after a label that no footnote explains is written after the label with a space, and a raised number, star or group of note numbers (`123`, `1,2`, `1-3`) right after a number or a word is written apart from it in any text, while raised cents after a price (`12,50`), a raised power after a unit or a one-letter name (`m2`, `x2`), a raised charge (`Ca2+`) and an ordinal (`21st`) stay with their word; name the known limit: a number with a raised power reads with a space (`10 6`); a table that cannot be rebuilt but has cells of several lines is kept as laid out, aligned in its columns, with a note; a narrow column at the edge of a page that runs past pictures on its own lines is read as one block; a date beside a name on a letter is not part of the address; name its known limit: a date with the month in words (`March 3, 2026`, a month and a year) and a short number after a label word (`Tel 0301`, `Kd.-Nr. 4711`) beside the name stay in the address block (the engine reads no date with its month in words, and such a piece has the shape of a street with its number; probes R2, R3, P10, R4, R5 of the Task b1 re-review, through `decided_over` with a 7 point body: one block as in 0.1.0); a column that goes on under a frame across the page is read on before the next column when its hyphen shows it, else the page is read band by band; a drawn row is one row when two column titles have as many lines, and a table with a rule after every second record then shows two records in one row; a line with a colon breaks only where the line above can end. The JSON part: `start` on a list. No internal names, no Oxford comma, no em or en dashes.
- [ ] **Step 6: release-notes/v0.1.1.md.** Add the fixes under `## Fixes` in the owner's voice, after the part 1 entries: short plain sentences, everyday words, no idioms, no Oxford comma, no em or en dashes, nothing the reader cannot know. One bold lead per fix, then what was wrong before and what Rezzer does now, as the existing entries do. Keep "Breaking changes: None." (the new `start` field is optional). Check the sentence of the colon lines (line 8 today, "keep their own line"): since part a a colon line that goes on a wrapped sentence is joined to it, so say that. Example of the tone: "**Numbered lists keep their numbers.** Before, a line that starts with 16 in a PDF became a list item with the number 1. Now the list starts at 16, as on the page."
- [ ] **Step 7: Full gate.**
  ```bash
  export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
  cargo nextest run --workspace
  cargo clippy --workspace --all-targets --locked -- -D warnings
  cargo clippy --workspace --all-targets --locked --target x86_64-unknown-linux-gnu -- -D warnings
  cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
  cargo fmt --all --check
  cargo deny --all-features --locked check
  cargo nextest run -p rezzer --test corpus
  cargo run --release -p rezzer-read-pdf --example region-report -- counts tests/corpus/pdf /Users/jordi/.cache/rezzer-forms-search
  cargo nextest run -p rezzer-read-pdf --test variants --run-ignored only generated_region_counts
  ```
  Expected: every command exits 0. `grep -n "$(printf '\xe2\x80\x93')\|$(printf '\xe2\x80\x94')" docs/formats/pdf.md release-notes/v0.1.1.md` finds nothing (macOS grep has no `-P`).
- [ ] **Step 8: Commit.** `docs: describe numbered lists, set-apart markers and tables kept as laid out`.

---

## Expected wrong count after each task of part 2b

| After | Fixes | Wrong |
|---|---|---|
| (part 2a) | | 180 |
| b1 | A7 39 | 141 |
| b2 | A5 86 | 55 |
| b3 | A2 9 (fallback: aligned laid-out block) | 46 |
| b4 | A6 33 | 13 |
| b5 | A4 5 | 8 |
| b6 | trace only | 8 |
| b7 | A3 8 | 0 |
| b8 | raised marks after words and marker groups (new generated facts: up at Step 1, back at Step 6) | 0 |
| b9 | a date pair on its own row joined to a heading (new generated facts: up at Step 1, back at Step 5) | 0 |
| b10 | none | 0 |

# scorecard

A development tool of Rezzer. It checks relational facts about a document against Rezzer's
model JSON (`rezzer read --json`) and counts how many hold. It is never linked into the
`rezzer` binary.

## The assertion file

A plain text file, one fact per line. Empty lines are skipped. A line that starts with `#` is
a comment. An assertion file `a/b.pdf.facts` belongs to the read `a/b.pdf.json`.

```text
# a comment
row: A | B@2 | C [table]
same_row: A | B [table]
not_row: A | B [table]
not_cell: A | B [pair]
cell_under: HEADER => VALUE [table]
pair: LABEL == VALUE [pair]
heading: TEXT [heading]
heading: TEXT level 2 [heading]
order: A << B [order]
text: TEXT [text]
link: URL [link]
```

### Kinds

| Fact | It holds when |
|---|---|
| `row: A \| B \| C` | one row of a table has a cell for each text, left to right in this order. Other cells may lie between them. A text is the whole text of its cell |
| `same_row: A \| B` | one row of a table has a cell of its own for each text, in any order. For truth that does not state the order of the printed columns |
| `not_row: A \| B` | both texts stand in the document, and no row of any table holds both, in two cells or glued in one. A text that is lost fails the fact |
| `not_cell: A \| B` | both texts stand in the document, and no table cell, no paragraph and no pair value holds both. One row may hold both, in two cells, and one line kept as laid out in two pieces. For a value that must not be glued to the label after it on its line, or a side note that must not be mixed into the text beside it |
| `cell_under: HEADER => VALUE` | a cell of a header row holds the header, and a cell in a later row of the same table holds the value, and the columns of that cell all lie within the columns of the header cell. A table that marks no header row has its first row as one |
| `pair: LABEL == VALUE` | a table row has two cells with text, the label then the value. Or a table read as label and value pairs or as totals has the two cells side by side. Or one line of text reads `LABEL: VALUE` (see below). A colon at the end of a label does not count. A pair holds only in the body: a form field listed beside the body is no pair |
| `heading: TEXT` | a heading block has exactly this text. With `level N` at the end it also has this level |
| `order: A << B` | both texts are in the text of the document, and the first place of A is before the first place of B |
| `text: TEXT` | one block or one table cell holds the text |
| `link: URL` | a link has exactly this target |

A fact that stands more than once in an assertion file counts once.

### Held, missing and wrong

Each fact gets one of three verdicts. Only a fact that is held passes.

- **held**: the read holds the fact.
- **wrong**: the read says something else. This is the bar for a release: no fact may be
  wrong.
- **missing**: the read does not say it. The texts stand, but not in the structure the fact
  names.

A fact with a text that the read lost is always wrong, but for `not_cell`: there it is missing,
since a lost text says nothing about one cell. `*` names no text and is never lost.
A text is not lost when it stands split over adjacent blocks or cells: over consecutive
blocks and cells with text, in reading order, the text starts at a word of the first one and
runs to its end, every one after it is a whole part of the text, and the last one starts with
the rest of it. A text that is a whole block (an exact text, or a `~` text of fewer than 10
words) must end where the last one ends. Cells of one table row must be all the filled cells
of that row. A `text` fact on such a split text is missing. A structure fact (`row`,
`same_row`, `not_row`, `cell_under`) names a cell by its whole text: for it a split counts
only over blocks that are no table cells, since a read that has the text only cut over cells
has no such cell. A `not_row` with a text that stands only split so is missing.

The value of a `cell_under` that is a label and its value (`Netto: 100,00`, an exact text with
one colon that parts them) may stand cut into two neighbouring filled cells of one row, the label
with its colon and the value. Such a pair never holds the fact, also not under its header. The
fact is missing, not wrong, when no table with the words of the header holds the words of the
label or of the value. Words count only when they stand together in one cell and are spelled the
same, capitals included. Known limit: the title of the pair is not in its table and is not looked
at, so a pair under a wrong title counts as missing too.

A text is not lost either when it stands down one stack of a table kept as laid out: blocks
kept as laid out that the reader wrote one under the other in the same columns, the Markdown
writes them as one aligned block. A stack is a chain of pieces whose columns overlap, each
piece the only one under the piece over it. A line with text only in other columns does not
part a stack (the lines of a side note and of the heads beside it interleave). The text must
be whole consecutive pieces of the stack, joined as lines join, from any piece of the stack on
(a `~` text may end inside its last piece). Such a text stands, but in no cell and no block: a fact on it
is missing at best, never held.
Otherwise:

| Fact | Wrong when | Missing when |
|---|---|---|
| `pair` | the label is paired with another value, or the value with another label | both texts stand, and no pair holds them |
| `row`, `same_row` | the texts are cells of one table, in other rows or columns | the texts stand, but not as cells of one table |
| `not_cell` | one table cell, one paragraph or one pair value holds both | a text is lost, or a text stands only split over blocks or down a stack |
| `cell_under` | the header and the value are cells of one table, not under the header | the texts stand, but not as cells of one table |
| `not_row` | a row holds both | a text stands only split over blocks that are no table cells, or down a stack |
| `heading` | a level is given, and the text is a heading of another level | the text stands, but not as a heading |
| `order` | the second text stands first | never |
| `text` | the text is lost | the text is split over adjacent blocks or cells, or stands down a stack |
| `link` | never | the link is not there |

### A pair in a line of text

The colons of a line part it into segments. A colon between two digits (`10:30`) parts
nothing.

- The label is the text before its colon. At the start of the line it is the whole segment.
  After an earlier colon it is the last words of the segment that hold no digit.
- The value is the text after that colon. After the last colon it is the rest of the line.
  Before another colon it is the segment without the words of the next label.
- `#` matches only the first amount of that value. `~` matches only at the start of that
  value, at word bounds. A line does not always mark where a value ends: a next label with
  no colon is still in the value. An exact text is the whole value.

`Netto: 100,00 Brutto: 119,00` pairs `Netto` with `100,00` and `Brutto` with `119,00`, and
never `Netto` with `119,00`. In `Netto: 100,00 Brutto 119,00` (no colon after `Brutto`)
`pair: Netto == #100` holds, and `pair: Netto == #119` and `pair: Netto == ~Brutto` fail. In `Name: Erika Mustermann Ort: Musterstadt` the line does not
say where the value ends and the next label starts, so no pair is read from it. The fact
fails there. That is the safe side.

### A pair with the value under its label

A label over its value in a table (`TOTAL HT | TOTAL TVA` over the amounts) is no `pair`.
Write it as `cell_under` with the class `[pair]`:

```text
cell_under: TOTAL HT => #95 [pair]
```

### Separators

- `row`, `same_row`, `not_row` and `not_cell` part their texts with ` | `.
- `cell_under` parts header and value with ` => `.
- `order` parts its two texts with ` << `.
- `pair` parts label and value with ` == `.

A line is split on the separator only when it has a space on each side. So texts like
`<1080>`, `a=b` and `KL. / CL.` stay whole.

A cell text that holds a literal `|` is written as `\|`.

### Texts

- White space is normalised: every run of white space is one space, and there is none at the
  ends.
- `<br>` is a line break. For the whole text of a cell a line break is white space.
- A word the truth breaks with a soft hyphen (before white space or at the end) holds two
  ways: joined (`quillwork`) and with a hyphen (`quill-work`). A copy without tags cannot tell
  a soft hyphen from a hard one, so both reads are honest. Nothing else holds it: not
  `quill work`, and not a read that writes the soft hyphen. Any other soft hyphen in the truth
  goes; a soft hyphen in a read stays. Where the lines of
  a block or cell join into its whole text, a line that ends in a hyphen after a letter joins
  the next line without a space when it starts with a letter (`quill-` and `work` give
  `quill-work`). Inside one line a hyphen and a space stay (`Brim- und Quill`).
- A bullet (`•`) with white space at the start of a text goes: it marks the text, it is no
  word of it.
- A list number with a closing parenthesis reads as one with a point: a text that starts
  with 1 to 9 digits, `)` and a space reads the `)` as `.` (`22) Ink` is `22. Ink`).
- The first block of each item of an ordered list carries the item's number, counted from the
  list's start, as the Markdown prints it (`16.`). A text matches the block's text, or the
  number, a space and the text (`Plain wages` and `16. Plain wages`), so a read with another
  number loses `16. Plain wages`. A text that names a line (`A@2`) is compared with that line
  alone, without the number. Order facts see the numbers in the document's text too. The number
  alone holds nothing: it is no amount (`#10`), no text of its own (`10.`) and no place of an
  order; a match must run on into the item's text.
- `A@2` means the text is the 2nd line of its cell. Lines are counted from 1.
- `~TEXT` means the place holds the text among other text. It is found only at word bounds.
- `#1234.5` means the place holds this amount, however it is printed. It is found in
  `1.234,50 EUR` and in `1,234.5`. The amount is written with digits and at most one point.
- The sign counts: `#-5` is found in `-5,00` and in `5,00-`, not in `5,00`. A hyphen after a
  letter or a digit is no sign (`RE-2026`, `1-2`).
- A point and a comma in one number: the last one parts the decimals. One mark more than
  once parts groups of three. A date or a version (`21.11.2020`, `1.2.3`) is no amount.
- `1.234` and `1,234` (one mark, three digits after it, one to three before) can be read
  two ways. The document decides: the mark that more of its amounts part decimals with is
  its decimal mark. In a document with comma decimals `1.234` is 1234 and `1,234` is 1.234.
  In a document with point decimals it is the other way. When the document shows no decimal
  mark, or both as often, the mark parts thousands: `1.234` is 1234.
- `*` alone means any text with a letter and no digit. It stands only for the label of a
  pair. It checks no label, so use it only when the label does not matter.
- A backslash takes the next character as it is. Write it before `|`, `[`, `]`, `@`, `~`,
  `#`, `*` and a backslash when they are text, and before a word that is a separator
  (`\==`, `\=>`, `\<<`).
- The target of a `link` is taken as written.
- Words that Rezzer adds are no text of the file: the page marker, "Found by" lines, picture
  notes and status marks.

### Classes

Every fact ends with its class in brackets: `[table]`, `[pair]`, `[order]`, `[heading]`,
`[text]` or `[link]`. The scorecard counts per class. The class may differ from the kind: a
`row` fact about a totals line can be `[pair]`.

A class needs 50 facts in a half before its share counts for a bar. With fewer the summary
writes "too few facts" with the counts. This holds for every set.

## Commands

```text
scorecard check [--names] [--set <name>] [--tsv <file>] [--regions-tsv <file>] <assertions-dir> <json-dir>
scorecard bar [--allow <file>] [--truth-change <file>] [--watch <file>] <before-dir> <after-dir>
scorecard trace <json> <anchor or text>
scorecard gen tagged <json>
scorecard gen invoice <pdf> <json>
scorecard gen fields <json>
scorecard gen all <pdf> <json>
scorecard strip-tags <in.pdf> <out.pdf>
scorecard half <name>
scorecard summary <title> <scorecard.tsv> <regions.tsv>
```

`check` prints `passed / total` per file and class with the wrong and missing facts, then the
totals per half. Without
`--names` a file is `#n` and no text of a fact or of a file is printed. Use this for private
files. `#n` is the place of the file's read among all reads of the set, in the order of their
paths. An error uses the same number.

Without `--names` an internal error of any command prints only `internal error`, with
`in file #n` when a read of a set was being checked. With `--names` each file is named and its
failing facts are listed, each as `WRONG` or `MISSING`. Use this for public files only.

An assertion file with no read is counted per half (`unread_files` in the table). Its facts
are in no count, so a set with such a file is not whole.

The scorecard table has the fields `set half class passed total unread_files wrong missing`.
`summary` also reads a table of six fields, from before `wrong` and `missing`.

`bar` compares two scored folders (`scorecard.sh` or `rescore.sh` writes them) that were
scored with the same tool. It reads the scorecard table, the `check-<set>.txt` files, which
must be written with `--names`, and the truth each folder holds in `truth/<set>/`. A fact of
a folder's truth that a file with a read does not list as failing is held there; a fact that
is not in a folder's truth is never held there. `bar` prints every fact whose verdict changed
(set, file, verdict before and after, fact), then every break:

- a set, half and class has more wrong facts, fewer passed facts or another total;
- a fact is wrong now and was not before;
- a fact that was held is not held now;
- a file has a read on one side only;
- a fact stands in one truth only, and the truth-change file does not name it.

With `--allow <file>` the facts named there may go from held to missing, and the fewer
passed facts this makes is no break. Such a change is marked `(allowed)`. A move to wrong
still breaks. With `--truth-change <file>` the facts named there may stand in one truth only:
each is listed with its verdict and left out of the counts. The closing line counts these
truth changes and the wrong facts among them, so that a task report can say why each is there.
A folder whose check scored, for a file and class, another number of facts than its truth
holds is refused: a fact of the truth that was never scored would count as held. (A swap of
one held fact for another in one file and class keeps the number and is not seen.) Both files have one fact per line:
set, file, fact and reason, parted by tabs; a line that starts with `#` is a comment. A line
of either file that names no change is listed (`unused allow`, `unused truth change`).
With `--watch <file>` it also prints, for each fact the file names, its baseline verdict,
its verdict before and after and whether the read of its file is the same in both folders. A
watched fact whose verdict after is not its baseline breaks the bar, whatever moved it (the
read, the check or the truth), and so does a watched fact that the truth after does not hold.
A watched fact leaves its baseline only when the watch file is changed on purpose, with the new
baseline and its reason. A fact that keeps its baseline never breaks, also when the read
changed. The file
has one fact per line: set, file, fact, baseline verdict (`held`, `missing` or `wrong`) and
the reason it is watched at that verdict, parted by tabs. A watched fact is found in a truth by
what it says, not by how its line is written: a truth that writes the same fact in another line
(other white space, a soft hyphen as a hyphen) still holds it. The reads are the folder's `dump/`, or for a rescored folder the reads its
`rescore.txt` names; without them `bar` refuses. Reads are compared byte for byte, so reads of
two releases (whose version fields differ) always count as changed.
`bar` exits with 1 on a break and with 2 when it cannot read a folder: a table of six
fields, a failing fact with no verdict or not in the truth, one fact twice for one file, a
check without names, no truth, a set of one folder only.

`trace` prints the kind, the certainty, the evidence ids and the bounds of the region at an
anchor, or of the regions that hold a text. It prints no text of the file.

`gen` writes facts from the file itself: from the tags of a tagged PDF, from the invoice XML
a PDF carries (ZUGFeRD, Factur-X) and from filled form fields. The JSON is the read of the
file with its tags. Each fact is written once per file. A `cell_under` fact is written only
for a value that stands once in its table. The `text` and `order` facts of an item of an
ordered list name it with its number (`~16. Plain wages`).

## What the truth is worth

- **Tagged truth is a drift check (truth from Rezzer's own tagged read).** The facts come
  from Rezzer's read of the file with its tags, and only facts that read holds are kept. So
  a set read with tags holds 100 % on the day its truth is made. A lower number later shows
  that the tagged read moved. It is no evidence that a read is right.
- **Tagged order facts stand within one flow.** An `order` fact is written for a block and
  the next block of its page that stands over or under it: half the width of the narrower
  one or more is shared. Two blocks side by side that the tags name one after the other
  give a fact only when a sign holds them together: the foot of a column and the head of
  the next column of a like width, which starts above that foot, a heading left of its block
  on the block's rows, a label that ends in a colon and its value on one row, or a sentence
  that runs on into a block that starts with a small letter. A next column may start with a
  heading: the like width is then that of the text under the heading. A heading left of a
  block heads it only when the block is as wide as the heading or wider. Other blocks side
  by side give no fact. A margin note and a line of a form, a head block and a date box, a
  title and a number box or the columns of a footer do not depend on each other. A reader may read either first. The tags' own sign
  of a flow, the structure parent of a block, is not in the read, so these tests stand in
  for it. A caption beside its picture gives no fact: a picture has no text to name. The
  last block of a page and the first of the next page give a fact too. The model does not say how a page is turned, so a page whose text is read
  in a turned frame gives no facts of a flow.
- **List numbers are the model's, not the Markdown's.** The view counts an item's number from
  the list's `start`, so a fault of the renderer that writes another number (a start dropped
  between two lists next to each other) is seen only by the render tests. The numbers of a
  tagged truth come from the same marker rule (`list_marker`) as the untagged read, so a fault
  that both share is not seen either.
- **Untagged rows are a lower bound.** The same file is read with its tags taken out and
  scored against that truth. Text extraction is shared with the truth, and tag conventions
  that the layout does not show count as failures. The number is a lower bound on
  structure. It is no proof of right values.
- **Invoice truth checks presence, not pairing.** The XML states amounts and names, but not
  how the page prints them. A total and a party name are `text` facts: the data is printed.
  An item line is a `same_row` fact. No fact from the XML says which label an amount stands
  with.
- **Form fields give a pair only when the body shows it.** A filled field becomes a `pair`
  fact only if the body of the read holds the label with the value as a pair.
- **Links are left out of `all`.** They come from annotations, not from layout.

`strip-tags` writes a tagged PDF without its tags. The read of that file is scored against the
facts its tags gave. The exit code is 3 when the file has no tags.

`half` prints `dev` or `held`: the half of a set a file is in, by a hash of its name. For a
file in a folder the name of the first folder decides.

`scripts/measure/scorecard.sh <commit>` runs all of this for the public sets.

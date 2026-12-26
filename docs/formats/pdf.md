# PDF

Rezzer reads the text of a PDF in reading order, and also the layer behind it: outline, annotations with author and date, form fields with their calculations, scripts, signatures and saved revisions.

Status: ✅ available since 0.1.0, the first release.

File types: `.pdf`. Rezzer detects the format by content, not by extension.

Built on (versions as checked on 2026-12-17):

- Rezzer's own crate pdfparts for the object layer. It has its own bounded parser for the file and uses [lopdf](https://crates.io/crates/lopdf) 0.48.0 only on a clean copy it writes itself. It reads metadata, page labels, outline, links, annotations, the tag tree, attachments, layers, threads, forms, scripts, signatures and revisions
- [hayro](https://crates.io/crates/hayro) 0.8.0 (with hayro-interpret and hayro-syntax) for the text with its position on the page, the exact glyph boxes under an annotation, page renders and as a fallback parser for broken files
- Rezzer's own crate barcodes for barcodes and QR codes. It uses [rxing](https://crates.io/crates/rxing) 0.9.4 (Apache-2.0) with bounds of its own
- Rezzer's own crate layoutregions for the layout of a page: its regions, the kind of each region with the evidence for it and the reading order
- Rezzer's own reader for the interpretation: headings, tables, the form logic, field formats in words and revision diffs

## What Rezzer reads

### Structure

- Text in reading order, also in columns and in sections side by side (see "The layout of a page" below). Every page starts with a marker that names its label and its number in the file
- Headings, lists and tables come from the tag tree when the PDF is tagged. Untagged PDFs get headings from the font size:
  - Bold is read from the font, also from the names of TeX fonts (`cmbx` and similar), whose files do not say their weight.
  - Sizes are counted by the characters with ink, so the padding of a form's data lines does not count.
  - A size that sets at least a quarter of a page's text, or 400 characters of it, is body text on that page and never a heading.
  - A line under 1.5 times the body size is a heading only when it starts in bold and is no label with a colon before its value.
  - Bold lines that read as an address or as sentences stay a paragraph with their line breaks.
  - A line that ends in an amount is never a heading. A line under 1.5 times the body size that holds only numbers, codes and dates is no heading either
- A star or a dash followed by padding (a mark in a form field) is no list bullet
- A soft hyphen (a mark for a place where a word may break, U+00AD) is never written. When it breaks a word at the end of a line and the next line of its block goes on with a small letter, the two parts are joined into one word. Before a capital or a digit the soft hyphen is dropped and the space stays. A soft hyphen that the page does not draw, inside a line before a space and a small letter, joins the word the same way. A word is never joined across columns, pages or table cells, and a soft hyphen at the end of a block is only dropped. In a tagged table, a word broken over two lines of one cell is joined
- A soft hyphen that the page draws inside a line, with more text right after it, is a hyphen you can see. It is written as `-` (`Quill- and ink`). On a page that draws one this way, a soft hyphen at a line end keeps its hyphen like a normal hyphen. Document properties, outline titles, annotation texts and the names, labels and values of form fields drop their soft hyphens too
- Footnotes: lines at the bottom of a page, in its smallest size and below all other text, that start with a note marker (`*`, `**`, `***`, `1)` or a raised number) are footnotes when the same marker stands after a word above:
  - Each one becomes a Markdown footnote at the end of the page, labelled by page and marker (`[^p2-4]`). Each marker above (also a raised number in a table header cell) becomes a reference to it.
  - The footnote text starts after its marker, because the label already names it.
  - A raised number that the legend does not explain stays text, set apart from its word.
  - A legend entry that no marker above points to stays a paragraph with its marker, because Markdown viewers hide a footnote that nothing refers to.
  - A legend line is never counted for the body size of the page. With `--notes full`, a note at the top of the page says how the footnotes were found.
  - A legend set in columns is cut into its footnotes, and an entry that wraps onto the next line stays whole
- A raised footnote number or list marker right after a word stays on the line of that word, however high the page sets it and in whatever order the file draws it. After a heading it is part of the heading, set apart from the last word (`Terms of use 1`). After a label it stays in the label and is never the value of the pair: the value of the field stays the value. A tagged file that marks the number as an element of its own reads the same as the file without tags
- Tables as cells. A tagged PDF gives its tables from the tag tree. On untagged pages Rezzer rebuilds a table from a grid of drawn lines, or from text in columns with white space between them
- A form often draws one grid over several sections with columns of their own. Rezzer cuts such a grid at a line across its width where the columns above and below differ, or where a header row starts whose column lines hang from its top. Each section is judged as a grid of its own. A section with text that is refused is named as a loss
- A title line (or two) right above such a cut, or right above the top of a grid that was cut, with no column lines across it, is the title of the section below. It becomes the caption of its table
- Lines without rules under such a header are read as its rows. Each value goes into the column it stands under. An empty field is an empty cell and the header row is the table's header row. A line that fills less than half of the columns joins the row above only when each of its parts goes on text in its column there and none is a number. Otherwise it is a row of its own
- Where a column line crosses a run of text in the space between two words (a value line padded into its fields), the text is cut there. A line inside a word cuts nothing
- A grid with more than 15 columns or with more than 60 % empty cells is read as a form or a chart. Rows of narrow boxes with one digit each (a boxed number field) are read as text, not as a table
- In a table without lines at least 80 % of the rows must stay inside the columns. The cells must be short (under 40 characters on median, unless most are numbers). A table that fails a check stays text, with a note that names the check
- In a table without lines a line that fills fewer than half of the columns is never a row of its own. It stays in the row above, each of its texts on a line of its own in its cell. When such a line starts in the first column and stands about a row step or more under the line above it, it may be a row of its own, and a note under "Not read" says so. The note is also given when the table does not show its row step. Such lines never make a table: the table needs enough rows that fill its columns
- Running headers and footers are marked in the JSON model; the Markdown keeps them as text. Text that is invisible on the page is listed apart, with its render mode
- Outline (bookmarks) with level, title and target page
- Page labels (i, ii, iii, then 1, 2, 3 and so on)
- Links: web links in the text, internal targets and named destinations. Internal links stay text, because there is no target to link to in the output. Only `http`, `https` and `mailto` addresses become links. Other addresses, such as `file:` or `ftp:`, stay text with the address as code
- Article threads (reading paths across pages)
- Arabic text and vertical Japanese text in logical order
- A large PDF written with `-o` becomes `<file name>.md` plus parts in `<file name>.parts/`: one part per chapter of the outline with its pages, like `pages 53 to 61`, and long tables cut into row ranges

### The layout of a page

A PDF page has no paragraphs and no tables. It has pieces of text at places, drawn lines and pictures. Rezzer reads this layout to find what the page means. It does not copy the layout.

Regions:

- Rezzer cuts each page into regions. It cuts at the boxes and grids the page draws, at the white space between columns and blocks and where the style of the text changes. Every piece of text ends in exactly one region
- Each region gets one kind: paragraph, heading, list, table, label and value pairs, totals, picture, barcode, code, footnotes, running header or running footer. The title on page 1 is a kind of its own
- A kind needs evidence. Each kind looks for its own signs in the region. For a table these are drawn cells, a header row and columns that the rows share. The signs add up to a score from 0 to 1000. A kind wins only when its score is high enough and clearly ahead of the next kind
- Where it can, Rezzer measures against the file itself, not against fixed numbers: its body text size, its heading sizes, the gaps between its lines. So a page set larger or smaller is read by the same rules
- In a tagged PDF a region that the tags state keeps the kind the tags give it
- Justified text stretches the gaps between its words. In a narrow column a line of few words can get gaps as wide as the gap between two table cells. Such a line still reads as a line of its paragraph when its gaps are even, it fills the width of its block and the other lines of the block end at the same right edge. The last line of a paragraph is never taken for a stretched line. A line whose parts hold a number or a `label: value` is a row of cells and stays out of the paragraph. Letters spread out over a whole line read as words, not as one word for each letter

Reading order:

- Columns are read one after the other, each from top to bottom. A title, a picture or a table across the columns parts them into bands
- A drawn frame or a line across two columns parts them into bands too: the text over it is read first, then the text under it
- Some pages run their columns on past the frame. Rezzer reads such a page column by column when its words prove it. The last word over the frame in the left column is cut by a hyphen, and the rest of it stands under the frame in the same column. The paragraph that goes on under the frame ends with a sentence. The right column goes on from its own text over the frame. Then the text in the frame comes after both columns
- When a word is cut like this and the words do not prove one of the two orders, the bands stay. A note says that the order is unsure
- In a tagged PDF the order of the tags decides such a page. The words decide where the tags do not cover the text, mix the two orders or do not run down the columns
- Text in an embedded form (a form XObject) takes the tags that the form names by a key of its own. A form without such a key takes the tags of the page, when nothing else on the page uses the same tag numbers. Else its text reads as text without tags. When the tags name the form itself, that counts first. Two forms with the same key and the same tag number read as text without tags
- Columns that go on past a frame without a word cut by a hyphen are still read in bands, without a note. Three columns, and columns that go on past two frames, are read in bands too, with a note when a word is cut there
- A page read in bands can be taken for columns when a word is cut before a capital, a digit, a quote or a bracket and a sentence under the frame starts with a small letter
- A picture between the two halves of a cut word stands after the paragraph with the word, also without a frame. This holds only when the line under the picture is a line of the same column. A caption keeps its picture
- Sections side by side are read one after the other, not line by line across both
- A label stays with its value. Rezzer pairs them in drawn boxes, in rows of fields between rules, on `Label: value` lines, for a label over its value and for a row of labels over the row of their values. The pairs become a table of label and value pairs
- A label without a colon that stands far to the left of its box, or to the right of it, names the box only when the page backs it up: at least two rows share the column of the labels and the column of the boxes, and their labels stand alike against their boxes. A single row like this stays unpaired. A heading or a line across the page ends such a column. The same text repeated right of the boxes, like a unit (`kg` or `EUR`), names no box. A single letter, a bold title and the lines of a paragraph beside a column of fields are never such labels
- One line with a colon alone is not enough. It is a pair only when its value is a number, a date or a code, when a gap stands before the value, when a line right over or under it has a label too, or when the page holds other pairs or a table. A title like `Rules in Eta: A Short Guide` stays text
- The rows of a table stay in order, a heading stands before its section and a caption stays with its picture
- The order of blocks that do not depend on each other has no meaning: an address beside a date box, boxes at the side, the columns of a footer. It can differ from the order you would read them in

Code:

- Code is often set in a monospaced font, where every character has the same width. Rezzer knows such a font by its flag in the file or by its widths. The name of the font does not count
- A listing is all lines in a monospaced font with no line of other text between them. Blank lines between its parts do not end it. A gap of more than about three blank lines does. Rezzer reads the listing as a whole. It becomes one code block when some of its lines start one or more characters further right than the others and it is not the rows of a table. Lines at the left edge, a comment that wraps to the next line and comments set in a column after their values are part of the block. A blank gap between two parts becomes one empty line. A listing on one page is one block, also when it stands on a drawn background, and every line keeps its indent from the leftmost line of the listing. The block keeps its lines and the spaces at their start, so the indent of YAML or Python stays. Rezzer does not read pairs, tables or lists in it. It does not guess the language
- A listing that goes on over a page break is read across the break. The running header, the footer and the page number do not end it. When the part on one page is code, the part on the other page is code too, even a single line. Each page gets its own block
- On a page where the monospaced font is used for code, Rezzer never reads pairs or tables in its code, at any length. A line all in that font between lines of text is a code block, even a single line. A monospaced word or statement inside a line of text is inline code, also when it fills most of the line. A paragraph with inline code stays one paragraph
- A table drawn with lines is a table on every page. Text in its cells is the text of the cells, also when it is set in a monospaced font, so a page with code keeps its tables whole. A value in that font a cell gap away from its label or from the other cells of its row is data too, and lines all in that font that are set in columns stay a table. Such pairs and tables read as on a page without code
- A forms page or an invoice often sets its values, an address or a whole page in a monospaced font. Those lines are no code. Rezzer decides first, for each page, whether the font is used for code, for data or whether that is not clear. It is code only on a page with text in another font and only where it is not set larger than that text. A form sets its values larger than its labels. On top of that, at least half of the lines in that font must stand in indented listings, or, on a page with no such line, the font must stand inside running text, a word space from the words beside it. A form sets its values a cell gap away from their labels
- It is data on the signs of a form or a print run: the page has no running text in another font, or the font is set larger than the text right around it, or its lines are set in columns, or a value stands a cell gap from its label. Such a page reads as any other
- When neither is clear (a page with running text and lines in that font, but no indented listing), Rezzer does not guess. A line all in that font is kept as laid out, with a note, and is never read as pairs or a table. Code inside a line of text stays plain text of its paragraph
- A listing that goes on from a page of code at the head of the next page is code there too, whatever that page is
- A browser draws a light box behind inline code. Such a box is no cell and no part of a table, and it does not split the paragraph. A box after a label that ends in a colon, or a cell gap away from the text, stays a form field. Lines in a column of a wider line, lines that end in one column like amounts and the rows of a table with wide gaps between its cells are no code either
- A monospaced word or statement inside a line of text becomes inline code, but only on a page where the font is used for code. It must be set on the same baseline as the text, not larger than it and about a word space away from it. A value that a form prints into a line of labels is set larger, off the baseline or a cell gap away, so it stays plain text. A number, an amount or a date stays plain text too. Inline code that goes over the end of a line stays one piece
- In the JSON the region of a code block has the kind `preformatted`

A region that no kind is clear for:

- When no kind is clear, Rezzer doesn't guess. The region is kept as laid out
- Its text is written as plain lines in reading order, one line of the page per line. Pieces that stand apart on a line get a wider gap. A line that starts further right than the leftmost line of its region keeps its indent. Where the widest indent of a region is over 32 characters, its indents are scaled down to that. The JSON keeps the true columns
- Regions that follow one another and line up in the same columns (a row of labels over a row of values) are written as one `text` block, each piece in its column. There the place of a piece is its meaning. A `text` block shows no bold or italic; the JSON keeps them
- With `--notes full`, a note under "Not read" names each such region and says why, for example: `the region at p1:b30 is kept as laid out, line by line: no region type has clear evidence for it` (`p1:b30` is block 30 of page 1). A region that is one line with one piece of text gets no such note: it reads as it stands. The JSON still lists it as `spatial` and `unsure`. It keeps its note in three cases: a limit left it whole, it is written in columns with other blocks, or the note names a kind it reads as (for example `it reads as header band or as heading about equally`)
- A region whose text is read whole is only kept as laid out, with its note. It is not listed as a picture
- A region is listed as a picture that needs vision only when something in it is not read. That is the case when a glyph has no Unicode mapping, when a separator drawn as a mark is not read, or when the page draws something in the region or within about one line of it that its text may not say: a picture, a code, a curve or slanted line (a signature or a stamp, for example), a bar, a line through the region or one that points at it, or an annotation that draws over it. A frame around the region, a shade behind it or a rule along one of its sides does not count. The picture is listed like `text kept as laid out at p1:b30, box 310, 511 to 539, 542`. With an output directory Rezzer cuts it out of the page render and writes it as `page-<N>-region-<K>.png`, so an agent that can see pictures can look at it
- A file gets at most 50 such pictures. A region read whole takes no place among them. A note says how many regions got none. They keep their lines
- No text is lost and no text stands twice

Merged cells:

- A merged cell has its text in its first cell. The cells it covers stay empty
- One note under the table names the merged cells by their text and place, for example: ``Merged cells: `VAT total:` (row 5 column 1) over 2 columns. Each has its text in its first cell, the cells it covers are empty.`` It names at most 20 cells and then says how many more there are

Found-by notes:

- Where Rezzer read pairs, a column of totals, footnotes or drawn separators from the layout alone, a note that starts with `Found by:` says how. For example: `Found by: label and value pairs from drawn boxes; the label is the smaller text at the top of each box.` The default `--notes brief` keeps only the note on separators, as it says that Rezzer wrote a character into values. `--notes full` shows all of them
- The note stands before the first block of its kind on the page (the notes for footnotes and separators at the top of the page). Each kind of note stands once on each page where it applies

How many notes you get:

- Notes cost an agent tokens, and many of them only say how a page was read. So the default `--notes brief` leaves those out: the note on a region kept as laid out because no kind is clear for it (also when two kinds read about equally, or one not clearly enough), the `Found by:` notes on pairs and on a column of totals, and the note on footnotes when all of them are linked to their markers
- `brief` keeps every note that touches a value or says that something is missing, where it stands: merged cells, a table line that may be a row of its own, a possible table not rebuilt, pages written as plain lines because the time ran out, hidden text, the note on separators drawn as marks, a region that reads as a table or as pairs that could not be built, a region whose bold or italic text is marked in the JSON only, footnotes not linked to a marker, pictures that need vision and every limit, warning and error
- One line under "Not read" says how many of its rows were left out. A `Found by:` note is no gap, so it goes without a line. `--notes full` shows all notes, as before. `--notes none` shows no notes and says so in one line where it leaves something out. Pictures stay listed with their need of vision at every level
- The JSON and the `losses` count in the frontmatter are the same at every level

Regions in the JSON:

- The JSON model lists the regions of every page in `regions`. The Markdown does not show this list
- `kind`: `header_band`, `footer_band`, `title_block`, `heading`, `paragraph`, `list`, `table`, `label_value`, `totals`, `figure`, `code` (a barcode), `preformatted` (a code block), `footnote_legend` or `spatial` (a region kept as laid out)
- `page` and `anchor`: the page and the block or table the region became, like `p1:b30` or `p1:t2`
- `bounds`: the box of the region on the page in points, as `x0, y0, x1, y1` from the lower left corner
- `certainty`: `exact` (the file states it), `rule` (found from the layout) or `unsure`. A region that is `unsure` with the kind `spatial` is kept as laid out. Text that a table finder did not read is `unsure` too, but it keeps its kind and is written as usual
- `score` and `evidence`: the score from 0 to 1000 and the signs that gave the kind, each with an id and its words, like `heading.size_ratio` with `1.27 times the body size`
- A table, a group of pairs or a row of fields that one of Rezzer's own finders found has the score 1000 and names the finder in its evidence, like `pdf.borderless.grid` with `a table without rules, found from its columns`. The score is no measure there
- Text that such a finder looked at and did not read stays the paragraphs, headings or lists it reads as. Its region is marked `unsure` and has the score 0. Its evidence says why the finder did not read it, like `pdf.borderless.refused` with `some of its text stands between its columns`
- `alternatives`: the kinds that also fit and lost, with their scores
- A region kept as laid out is a block of type `spatial` in the body. Its `lines` hold `pieces`, each with its text and the character column `col` where it starts. Bold, italic, links and footnote references are in the `spans` of a piece
- `grid` says where such a block stands on the page. `col` is the column of its left edge, counted from the leftmost text of the page in character widths. `joins` marks a block that goes on in the columns of the block before it

Large files and the time limit:

- The work on one page is bounded, also on a page with tens of thousands of pieces. A part that a bound leaves uncut is kept as laid out, and its note says that a bound left it whole
- When a file is too large for its time limit, Rezzer stops reading text early enough to write what it has read
- Pages it has no time to lay out are written as plain lines, one line of the page per line. Headings, lists, tables and columns are not looked for there. One note names these pages
- A second note names the pages whose text was not read. Nothing is dropped without a word

### Metadata

- Info dictionary: title, author, subject, keywords, creator, producer, dates with their time zone
- XMP metadata, also PDF/A
- Document language and PDF version
- File facts in the frontmatter: pages, tagged, encrypted, signed, signatures, revisions, form fields, whether it has scripts and layers
- Title and date from page 1 when the file has none. The largest heading in the top third of the page is the title (`title_from` says so)
- A date is the document date only when something marks it as that: a date label such as `Datum`, `Date`, `Fecha` or `Erstellt am` right before it on its line or right over it, or, in a two-column table of labels and values in the top half of the page, a label cell with the date in the cell beside it
- A label marks one date only: the date must be the only date in its column of the page, dates in short or long forms counted (`16.01.`, `16.01.26`, `16. Januar 2026`). So a label over or before a list of dates, or a table row whose list goes on below it, marks none of them
- The date is written as `document_date`, and `document_date_from` names the label. When the file has no date of its own, the date found is also the `source_date`, with `temporal_confidence: explicit`
- A date that nothing marks is never taken, also when it is the only date at the top of the page; a loss then says how many dates stand there. Dates are read only when they read one way: `01.02.2026` and `2026-02-01` as written, `02/13/2026` only because 13 can only be the day

### Print-run forms

Pay slips, tax notices and similar forms are often printed in two layers: a template with the labels, rules and boxes, and a data layer with the values. The data layer is often set in a fixed-pitch font, and each value is padded with spaces into its place. Rezzer reads both layers as one page.

- Each line of the data layer is read, also when it is moved into place on its own. The padding is no text: a value starts where its ink starts, and spaces are not counted for the size of the text
- A label in the template and a value padded onto the same line read as one line, label first, like `Auszahlungsbetrag 1.234,56`
- Boxed fields: a drawn box with a small label at its top and a value under it is a field. Fields in a row or in a column of boxes become one table of label and value pairs. A box with only its label is an empty field, shown as a grey `empty` mark. With `--notes full`, a note before the table says: `Found by: label and value pairs from drawn boxes; the label is the smaller text at the top of each box.`
- Rows of fields between rules: a header grid whose column lines hang from the rule above, or a block of labels with their values on the same lines, is read the same way. Each label is smaller than its value and pairs with the value beside it or under it. With `--notes full` the note says: `Found by: label and value pairs from rows of fields between drawn rules; each label is the smaller text and pairs with the value beside it or under it.`
- A column of totals: a narrow column drawn with horizontal rules only, beside a grid whose rules line up with it, joins that grid as one more column. Each total label in it pairs with the amount under it. With `--notes full` a note says that the amounts of the column are read as one more column of the table
- A header band of drawn cells over value lines: each value line is cut at the column edges of the band, and the lines are the rows of the table. An empty field stays an empty cell in its column
- One grid over several sections with columns of their own is cut into one table for each section
- Separators drawn as marks: some forms print an amount or a date in a row of boxes, one digit a box, and draw the decimal comma or the date points as small marks between the boxes. Rezzer puts the separator back into the number, written as the file writes amounts and dates as text elsewhere. A note at the top of the page says how many separators were found this way and how they are written, for example: `Found by: 1 decimal separator and 2 date separators on this page are drawn marks, not text; they are written as "," and "." as in 15 amounts and 2 dates written as text in this file.`
- Check boxes: a small square drawn on the page, about as high as the text beside it, is a check box. A mark in the box ticks it when it has the shape of a tick: a cross, a check mark with its short leg on the left, one slanted line across the box, a letter `X` or a check sign. A dark square drawn in the box ticks it too, and so does a box filled in black in a row of options, or in a column of options at an even step, where each box has its label and there are at least as many empty boxes as filled ones. In a column, a filled box is ticked only when an empty box of the column stands above it. A filled box above all empty boxes of its column is unsure, because square bullets over a column of boxes look the same. Other filled squares are bullets, not boxes. The box is written where it stands as `[x]` (ticked), `[ ]` (empty) or `[?]` (unsure), its label after it, like `[x] Monthly plan`. In a row of boxes where each box has its own name in the lines right over it or right under it, that name is the label, like `[ ] Retirement plan`. The name is then written once, after the box, not also where the page prints it. The lines of a name are joined when they have the same size and weight, stand about one text size apart and start at the same edge or have the same middle. A heading or a row of values over the names is kept apart when it is set larger, bolder or farther away, when it is not in line with the names, or when it runs over several boxes. When Rezzer cannot tell the name of a box apart from other text, for example a text between two rows of boxes, a line over several boxes that does not split into one name per box, or names with a different number of lines in one row, the boxes are read without names, with a note. A label beside the box comes first. Squares that a drawn line runs through or ends in, like the points of a chart, get no such label. A box is unsure when the mark lies only partly inside it, or when other ink stands in it (a circle, an arrow, a plus sign, a gray square) and its row or column holds other boxes. Alone, such a square is no check box: it stays as drawn and its text is plain text. The frame of a box, its fill in any gray, hatching (three or more parallel lines) and a bevel along its edges are no mark
- In a grid of options, each box is named by the head of its column after it, like `Paid by the hour? [x] Yes [ ] No`. In a table whose header names the column already, the cell holds only the box. A line that ends in a box ends there: the next line is the next statement
- A paragraph that starts with its only box is written as a task list item. In the JSON the run carries `mark` with `checked`, `unchecked` or `unsure`, and `no_label: true` when no text beside it and no heads name the box. A box under a form field is left to the form: the field's own state is written there
- Form field values stand in the page text where their box is. A value the page does not print (a filled field whose look is not drawn) is written at its box, and a check box field as `[x]` or `[ ]`. A choice field writes the text of the chosen option, not its export value. A password field writes `(hidden)`, never its value. A value the page prints and the field holds is written once, also when the page prints it a little beside the box. When that text stands as near to another field as a label does, it may be that field's label: then both are kept, with a note. A small text printed inside the top of a field's box is its label. When the page prints something else in the box, both are kept with a note that names the field. Text in a form field's box is a value, never a heading or a list item
- A check box field is ticked when its state or, without a state, its value says so. When the two say different things, the box is written as `[?]` with a note
- A form field value pairs with the label the page prints for its box: under the box, over it, or on its line to the left. Distances are measured to what the page shows of a field: its drawn box or its line, else the ink of its value. The box a form file gives a field is not drawn, so it counts only when nothing else is there. Each text goes to the field it is clearly nearest to. When a text stands about as near to two fields, the page decides: the texts that name one field without doubt show on which side of their fields the page prints its labels, and at what gap. The text then goes to the field on that side at that gap. The smaller the lead of that side, the smaller the distance it may overrule. When the page shows no side, a text as near to two fields names neither, and so does a text that stands mostly in the gap between two boxes. When a field has a text under it and one over it, the same rules decide. A title that is not in line with the field, or that stands over two fields of a row, gives way to the field's own label on the page's side. A heading, a bold title among regular labels, a line of only numbers, an instruction line, a line much wider than the box or the title at the start of a row of check boxes is no label of a text field. One text labels one field only: when a check box and a text field both could take a text, the nearer one gets it, and when both are as near, neither does. This holds for a label beside a check box, for a name over or under it and for the head of a column of check boxes, also for a check box the page only draws. A check box that loses its name is written alone, and the name stays where the page prints it. When a text field takes a column head, every box of that column is written alone. The pairs stand as a table of two columns after the note `Found by: the values of form fields, each paired with the label the page prints under, over or beside the field's box.` When a label is not clear, the value stands alone
- A value drawn without a form field mark (some tools flatten a form this way) is read as a field's value when it stands on a drawn line or in a box of one line that runs clearly past it, and a smaller label is its own under, over or left of it. It is then paired with that label and is no heading
- Each kind of note stands once on each page where it applies

What stays under "Not read", with the reason:

- A page whose check boxes are all empty: a choice marked in another way, for example with a stamp, may not be read
- A check box with no text beside it and no row or column head: its state is written where it stands
- Empty squares with no label on a page where no box is ticked or labelled: they are not read as check boxes. A note says how many when a text stands near a square on any side. Squares with no text near them, and squares that a drawn line runs through or ends in, like the points of a chart, get no note
- Check boxes on a page that draws more than 32,768 straight lines: the lines that tick a box may be among those not looked at
- A separator drawn as a mark when the file writes no amount or date as text, or writes them in two styles, so Rezzer cannot tell which sign it stands for
- A box with text in three styles or more, or with its label below the value: its text stays as it is and is not paired
- A field cell whose lines are an address: it is left out of the pairs of its row and read as a whole
- A grid or header band that is not read as a table, for example because its text is much smaller than the body text, as in a picture of a page
- A date at the top of page 1 that no date label marks: it is not taken as the document date

### Invoices and other business documents

Invoices, offers, orders and delivery notes of one or two pages read as their title, their fields, their line items, their totals, their address and their footer.

- The title is the largest heading in the top third of page 1. A larger name in the recipient address is no title. A title beside a block of small field lines stands on its own, and the field lines become a table of label and value pairs
- Line items without upright rules are one table. A horizontal rule as wide as the items ends the table. A rule right under the header row does not, and rules between every row do not either. The totals below the end rule (`Nettobetrag`, `USt 19 %`, `Gesamtbetrag`) become label and value pairs
- Amount titles set flush right over their column head that column. Two column titles set close together, like `Menge Einheit`, are cut at the word space over the gap between their columns
- A line a little larger than the body text is a heading only when it starts in bold. An address in bold stays one paragraph with its line breaks, and two bold lines of a sentence stay one paragraph. A bold label with a colon before a plain value, like `Bestellnummer: 00000`, is no heading
- A footer in columns (address, bank, register) is read column by column, each column one paragraph with its line breaks. White space drawn at the left margin does not join the columns. In a file of two pages, a footer line at the bottom of both pages is a running footer
- Logos of the template do not make a page need vision: a small picture in the top or bottom 18 % of the page or in a corner that alone covers less than 2 % of the page, or the same picture on every page of a file of two pages or more that covers less than a quarter of the page
- A Code 128 drawn as bars is read and listed once, below its place

What stays under "Not read", with the reason:

- Blocks of short lines side by side that are read one block after the other: if their lines were rows of a table or labels beside values, those rows are not kept
- A block of three lines or more, set in three parts or more, that is not read as a table and has no caption near it

### Hidden logic

- Annotations: highlight, underline, strikeout, squiggly, free text, sticky notes, ink, caret, stamps, shapes and others, with author and date. A markup annotation quotes the exact words under it. Replies stay with their annotation, and a review state marks it as resolved
- Form fields: name, label, type, value, flags (read-only, required, multiline and others) and options. When the page prints a label for a field, the Form table gets a `Label` column with it, and the JSON has `printed_label`. An empty field and a single check box get their label too, also on a tagged page. A text without letters (a number beside a box) is no label. The column is left out when no field has a printed label. A choice field shows its export value with the shown text after it, like `wx (Wexa Mill)`, and the JSON has `display`. A password field's value is `(hidden)`
- Form calculations: the calculation order and the fields each calculation reads (from `getField("...")` calls)
- Field formats in words: `AFNumber_Format(2, 0, 0, 0, "$", true)` becomes `number, 2 decimals, "$" before the number`. The same for date, time, percent and special formats (ZIP code, phone number, social security number)
- Each field gets a role: input (the user fills it), result (a calculation sets it) or constant (read-only, no calculation)
- Scripts: document JavaScript, open actions, page and field actions. Listed with their text, never run
- Digital signatures: signer, date, reason, location, kind (field, usage rights, certification), whether the signature covers the whole file and how many saves came after it. Signatures are not verified
- Revisions: each incremental save, with its date and what changed
- Layers (optional content) with name and default visibility
- XFA form data is found and said, not read

### Pictures and embedded files

- A page without a text layer, with glyphs that have no Unicode mapping or with large pictures needs vision. It is listed with the reason. With an output directory (`-o` on the command line), Rezzer renders it to a PNG file at 144 dpi, at most 16 million pixels
- Small pictures (1 square centimeter or more, together under 2 % of the page) do not make the whole page need vision. Each one is written at its place in the text with its box in points. With an output directory, Rezzer cuts it out of the page render with a margin of 8 pixels and writes it as `page-<N>-pic-<K>.png` (picture K on page N, in reading order). On a very large page, where the page render is coarser than 144 dpi, the crop is rendered again at 144 dpi
- A small picture is a logo when it does not look like a barcode or QR code and lies in the top or bottom 18 % of the page or in a corner, or when the same picture is on every page of a file with two pages or more. A logo is written as "logo or small picture" with its box. It does not need vision. All other small pictures are marked "Needs vision", unless a code is read from them
- Equal pictures share one file. The same picture on three pages is one PNG, and each place links to it with its own box. The list of pictures that need vision has it once, with its pages and boxes. When the page of its first place is not rendered, the file is cut from the next page that shows it. The overview counts the places and the distinct pictures
- In a tagged file, the alt text of a Figure goes to the picture drawn inside it. A Figure that marks no picture gives its alt text to the one new small picture of its page. Every other Figure alt text stays in the text as "Figure (not matched to a picture): " and the alt text. It stands at the picture the Figure marks, else at the first picture of the page, else at the end of the page
- A picture at the same place on at least 3 pages and half the pages is page furniture, like a running header. It is not listed
- Attachments are listed with name and size. They are never opened

### Barcodes and QR codes

- Rezzer reads QR Code, Data Matrix, Aztec, PDF417, Code 128, Code 39, EAN-13, UPC-A and ITF, also turned a quarter or a little. It reads them with and without an output directory
- It looks in small pictures (logos and page furniture too), in pages that need vision and in codes drawn as paths (many small squares or bars filled in any solid color, on one module grid, with the pattern of a code: the finder squares of a QR code, the solid L of a Data Matrix, the bullseye of an Aztec code, the start bars of a PDF417 or bars of a linear code of any length, at least two modules long, each bar and space a whole number of modules wide, with free space at both ends; light modules on a dark field count too).
- A page that needs vision is read once at its own scale with two quick attempts; the likely codes on it are looked at again finer. A small picture that gives no code is looked at again at its own resolution when that is finer than the page render. A code drawn as paths is rendered again with each module on 3 whole pixels and read from that render first; a read of a coarser render inside it (the page's own, at a pixel or so a module, where the decoder can read wrong digits) is not taken: on a page that needs vision the finer read decides, and a part past those rendered again is checked against its bars as a picture's is. Its crop is written as `page-<N>-code-<K>.png`
- A code the decoder reads from a picture or a render is listed only on evidence that it is there. Screens of dots or lines, letters and noise can read as a code
- A linear code must stand in bars that fit what was read. On lines along it (upright, lying or along the slanted line it was read on), one after the other across its bars for at least 4 modules within the box the decoder gives, its bars and spaces are those of the value read. For EAN-13 and UPC-A these are the widths of its digits and guards. For Code 39 and ITF they are the narrow and wide bars of its characters. For Code 128 they are a start, symbols of 11 modules and the stop
- Each bar and space must be within 0.4 of a module after the spread of the ink (up to half a module where a module is under 2.5 pixels), with paper for 3 modules at both ends. Past the edge of the render is paper, as the decoder takes it, and an end bar cut by that edge may be narrower
- A matrix or stacked code must hold something: a screen read on the grid of a code gives code words of nothing but padding. A code read within a drawing of paths that looks like a code needs no more, because the drawing already has the pattern of a code. A read elsewhere on that page is checked
- What fails is not listed, and it is said without its value: the page or the picture says "a part read as Code 39, middle of the page, that its bars do not confirm, not listed" (or "that holds nothing" for a matrix code), once for each place. Checking the reads counts against the time for reading codes. When that time runs out during a check, the check stops and the pages not read for codes are named. The barcodes crate on its own still returns such reads; Rezzer checks them where it lists the codes
- A small picture with a code is named after the code, for example "QR Code, box 480, 40 to 570, 130". It does not need vision and is not in the list of pictures that need vision. Below its first place, each code has a line with its kind and its content: `QR Code: https://example.org/t/dNuKThV1`. Later places of the same picture say "its codes are listed at its first place on page N"
- The content is data from the file. It is escaped for Markdown and never run or followed. Only `http`, `https` and `mailto` addresses without hidden characters become links, as for links in the text. Content of several lines is a code block. Control and format characters show as their symbols or as `<U+XXXX>`. Bytes that are not text are shown as their size and in base64
- A code read from a page that needs vision is listed below the page picture with its place in words, by thirds of the page as its text reads: `Code 128, middle left of the page: 0000000001`. The page still needs vision for the rest of it. A code drawn as paths, or a picture that looks like a code, has the box of its bars or of the picture when it is read again from that part of the page and is the only code there (a linear code only when its bars fill that part). Otherwise a linear code has the box of its bars as the decoder sees them in the render, and a matrix code the box of its finder patterns, a little widened. One code read along two lines is listed once; two equal codes one over the other are listed twice
- A code printed with a barcode font (its bars are the glyphs of a font, as online shops print Code 128) is no text. Its glyph text (`Í%"$"*%!)Î`) never goes into the page's text, so it is not glued to the label or value beside it
- A run of glyphs is taken for such a code only on the evidence of its shape. Each glyph must be upright bars of one height or a space. Ink under the bars, such as the digits of a human-readable bar font, is allowed. The bars as the page shows them must fit a code. This is read from the outlines the same way for TrueType, Type1 and CFF programs. The widths of a font and odd characters are never evidence
- A font with a glyph that is not bars or a space (letters, curves, an L, bars of other heights) stays a text font for the page. A font's name never takes a run on its own. A name with a symbology as a whole word (such as `Code128`, `EAN13` or `C128` in `BC C128 HD Wide`) only lets a shorter run of bars count
- Shows that continue one another on one baseline (a code shown a glyph or a few at a time) are looked at as one run. A run with several codes is cut between them. A font found to print codes on a page prints codes in all its runs of bars there. Text under an ActualText keeps that text
- Once a part of a run fits, the run leaves no glyph text. Its other pieces of 4 bars or more are code regions too and are named "a barcode printed in a barcode font", "not decoded" when the decoder reads nothing there
- Its part of the page is rendered again with each module on 3 whole pixels and read. When the bars of the glyphs are a Code 128, a read there must be that value. A read that fails is not listed and is said as a part read as Code 128 "that the bars of its glyphs do not confirm"
- A code read is listed as a code drawn as paths is. One not read is listed with its crop as "a barcode printed in a barcode font", with its box or place, as "not decoded". It needs vision
- A page looks at most at 50,000 glyphs drawn as bars; past them a note says so and those glyphs stay text. A page also looks at no more than 8,192 different glyphs drawn as bars. Past them, or when the memory limit holds no more, the runs of bars are not read as codes and leave the text. A note says so
- A picture that looks like a code but gives none keeps "Needs vision" and says "barcode or QR code found, not decoded". A drawing that looks like a code but gives none is listed with its crop as "a drawing that looks like a barcode or QR code" and "not decoded", and needs vision. On a page that needs vision as a whole, the page picture says so with the place in words: "a drawing that looks like a barcode or QR code, top right of the page, not decoded" ("part of a drawing" when codes read there do not reach its ends). Two equal codes side by side closer than their quiet zone cannot be told apart and are said that way. Ruled tables, checkerboards, zebra rows, heatmaps and bar charts are not taken for codes
- A page reads at most 8 drawings that look like a code. On a page that needs no vision, a loss says how many more there are; they are not read and not listed. On a page that needs vision, each of them that the page's own read gave no code is named in the page picture with its place and "not scanned", and a loss says why
- The render of a page that needs vision is also searched for printed codes that the decoder did not read. It uses the same rules as codes drawn as paths, and looks only for signs of a code, not of a screen:
  - Modules are at least 2 pixels of the page render (144 dpi).
  - A linear code has bars at least 3 modules long, of several widths, whole modules give or take the spread of the ink, with paper past their ends and at least 20 bars. 8 bars are enough when the code runs off the edge of the page at one end (a bar cut by that edge in its band past its last bar) and shows its quiet zone at the other.
  - A matrix code has paper around it inside the page, or at least two whole QR finder patterns with their light separators in one row or column of modules.
  - Letters, halftone screens of dots or lines, hatching, rulers and the edges of a small picture drawn large are no code.
- Each one is named in the page picture: "a printed part that looks like a barcode or QR code, top left of the page, not decoded" ("only in part decoded" when a code read there fills only a part of it). This covers two equal codes side by side closer than their quiet zone, a code cut by the edge of the page and a code with short bars. QR codes touching or close side by side, and a QR code cut by the edge of the page, are said when fewer QR codes are read there than their finder patterns show (three for each code). A code cut to fewer than 8 bars is not named
- When a lighter line runs across the bars of a code read from a page that needs vision, the page picture says that it may be two codes, one not decoded: two equal codes one over the other with little paper between them blur into one in a scan. The code is listed once
- A code read on several lines across its bars, with boxes one after the other along them and its bars going on between them, is one code, listed once and boxed by all its bars.
- A dark line across the bars of a code (a rule or a stroke) cuts them in two, and each part reads as the code. The code is listed once, boxed by all its bars, and the page picture says "a dark line runs across the bars of the Code 128, top left of the page: it may be two codes, one not decoded", as two equal codes one over the other with a dark line between them look the same. With paper between them, two equal codes are two
- A code in the page furniture (the same picture at one place on many pages) is read once and named once, at its first place, with its pages. Furniture without a code stays unlisted
- Equal pictures are read once
- The overview counts the codes by kind, and the pictures that look like a code but gave none
- In the JSON, the codes are in `codes` of their asset: kind, text or base64 and the size of the payload in bytes. For a page picture they also have the box on the page in points (`box`) and the place in words (`place`)
- Bounds: 10 seconds a picture, a quarter of the time limit for the file and a 24th of it more for reading very long pictures again in shorter parts, 50 codes a picture, 500 a file, 64 KiB a code, 500 parts of pages rendered again a file, pictures up to 100 million pixels, read in tiles of up to 4 million pixels. What is not read because of a bound is named in the output. When the time for codes runs out, the pages not read for codes are named in an info note and the read stays complete: their pictures keep their need of vision. When the time for the shorter parts runs out, very long pictures are scanned as a whole and an info note names their pages. When a page has more than 2,000 groups of small shapes to search for codes, only the largest 2,000 are searched and a note says so
- A PDF with a user password is read with `--password-stdin` (command line) or the `password` option (MCP). The password never shows up in the output, in the logs or in the cache

### Local vision

Some parts of a PDF hold no text that Rezzer can read: a scanned page, a photo, a chart or a diagram drawn as a picture. With local vision a model on your machine reads them. It is off until you run `rezzer model pull` once. Then `rezzer read file.pdf --vision` (or the `vision` option of `rez` over MCP) reads them.

- What is read: with `needs` (the default of `--vision`), every page and picture marked "Needs vision" and each region kept as laid out that is listed as needing vision. With `all`, also every table and every figure that Rezzer found in the layout. With a list of IDs, only those parts. A page ID like `page-3` reads all parts of that page. A part ID like `page-3/table-1`, as a failed part is named, reads that part. A picture marked "No vision needed" is read only when an ID names it
- A page without a text layer is read as a whole. The model finds the headings, paragraphs, lists and tables on it, and they become the text of that page. A table becomes a Markdown table when each of its rows has the cells of its header. Otherwise it stays text. They take part in the sections, the pages of the answer and the overview like any other text
- A picture, a chart or a diagram on a page with a text layer is cut out of the page render and read on its own. The reading stands right below the picture. A diagram comes as Mermaid. A table in the reading becomes a Markdown table under the same rule as on a scanned page. Its cells are not compared, because there is no table from the text layer to compare with. The picture link stays
- A picture too large for one model call is read in pieces. When the pieces stand side by side, a note in the reading says so. When the text where two pieces overlap does not match, both copies are kept and a note says that lines near the seam may appear twice
- A table that Rezzer read from the text layer keeps its values. The model reads the table cut out of the page, and its Markdown table goes beside it, followed by "Cells that differ:" with the row, the column, the text layer value and the model value. When a table has merged cells, the cells are not compared and a note says so. When the model's answer holds no valid table, its text is kept as it is, a note says so, the cells are not compared and an `uncertain` loss names the table
- A part the run leaves out on purpose is listed in the Embedded section under "Parts the vision run left out", with the reason. Examples are a logo or a picture repeated on many pages under `all`, and a picture on a scanned page that is read as a whole. This is a note, not a loss
- The model's text is never mixed into the text of the file

A picture can carry one of three markers:

- `:status[Needs vision]{yellow}`: the picture may hold content that is not in the text
- `:status[Read by model]{blue}`: the local model read it. The reading starts with a line like "Read by a local model (qwen3.5-4b-q4_k_m), certainty 0.82. This is a reading, not the file's text."
- `:status[No vision needed]{grey}`: Rezzer knows why the picture needs no look, for example a logo, a code that Rezzer read or a picture repeated on many pages. The reason follows in brackets

A picture without a marker needs no vision, and Rezzer has no reason to show for it. On a scanned page the marker stands on the first block and on each heading and table the model read.

Certainty goes from 0 to 1. A reading below 0.5 is kept, and it also gets an `uncertain` loss that names the part.

The frontmatter of a vision run has `vision_model` (the model), `vision_read` (the number of pictures and pages read) and `needs_vision` (the number of parts that still need vision). Over MCP the result also lists the IDs in `vision_read` and the parts that failed in `vision_failed`. A page with several pictures counts as read only when the model read all of them in the same run, so a retry of one part like `page-3/picture-2` leaves the page marked "Needs vision". A picture marked "No vision needed" that a list of IDs names counts as read when the model read it. A table or figure that Rezzer read from the text layer counts in neither number: the model's reading of it is an extra. When that reading fails, its loss is an info note that says nothing of the file is missing, and the result stays complete.

A watchdog stops the reading of one page, one picture or one piece of a large picture after 5 minutes (`call_timeout_secs` in the `[vision]` table of the config file). A normal reading takes 10 to 30 seconds. The watchdog does not cover the search for the text regions on a scanned page. While the model takes in the picture, it cannot be stopped: the watchdog stops it when that step is done. The vision run as a whole has no time limit. A part the model could not read is listed under "Not read" with the reason, and the run goes on with the next part:

- `limit`: the call ran past its time limit and was stopped, or the vision job was cancelled
- `unsupported`: the model cannot take the picture at this size, or it gave no text. An ID that names no part of the file is listed here too, as an info note
- `internal`: the model failed

Before the model loads, Rezzer checks the memory. On Linux it checks the memory that is free. On macOS it checks the memory built into the machine, so the check passes even when other programs use much of it. If there is too little, the run fails with a message.

## Example

Real output of `rezzer read` for two files of the test corpus, cut to the parts that show the form logic and an annotation. From `pdfjs-text-field-calc.pdf` (the empty page markers and the Embedded section are cut):

````markdown
## Logic

### Form

| Field | Type | Role | Value | Format | Rule | Reads | Flags |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Source | text | input |  |  |  |  |  |
| Mirror | text | result (calc 1) |  |  | script, see below | Source | read-only |

### Graph: form

Kind dependency, 2 nodes, 1 edge.
```mermaid
flowchart LR
    n_f1["Source (input)"]
    n_f2["Mirror (result, calc 1)"]
    n_f2 -->|"reads"| n_f1
```

### Calculations

Mirror, calc 1:
```javascript
event.value = this.getField("Source").value;
```
````

From `pdfjs-annotation-highlight.pdf` (the frontmatter and the overview are cut):

```markdown
:status[Page 1]{grey}

Highlight

Lorem ipsum dolor sit amet

> [!NOTE] Highlight by Tim van der Meij, 2015-12-30T15:22:48+01:00
> > Lorem ipsum dolor sit amet
>
> Highlight content
```

No file of the test corpus has a barcode or QR code. This part comes from a generated invoice: a QR code picture in the bottom right corner and a Code 128 drawn as bars. It is the real output of `rezzer read invoice.pdf -o out`, cut to the overview and the page:

```markdown
## Overview

- Pages: 1
- Images: 2
- Codes: 2 (Code 128 1, QR Code 1)

:status[Page 1]{grey}

## Invoice 2026-114

Two chairs, 240.00 EUR

Pay within 14 days.

![Code 128, box 72, 600 to 197, 640](invoice.pdf.assets/page-1-code-1.png)

Code 128: RZ-2026-114

![QR Code, box 480, 40 to 570, 130](invoice.pdf.assets/page-1-pic-1.png)

QR Code: [https://example.org/t/dNuKThV1](https://example.org/t/dNuKThV1)
```

## Known limitations

- XFA forms are not read. The output says "XFA form data present, not read"
- A value drawn without a form field mark is read as the page sets it when Rezzer finds no field for it: a value set large can then read as a heading. This happens when no drawn line or box under it runs past it, when it has no smaller label of its own, when it is the only such value on the page, or when two such fields stand so close that their labels are not clear
- An option button or a check box that is one of several boxes of its field gets no label in the Form table: the label beside it names the option, not the field
- A section title in the same size, weight and line as the labels, that stands clearly nearer to a field than the field's own label, on a page that prints its labels on both sides, can be taken as the field's label
- A printed form number or similar text right beside a field can become its label. Its parts can be taken too: a hint in brackets, or the first of several column heads over one field
- Labels in a tight form where every field has a text under it and a text over it at about the same distance, and nothing on the page shows which side the labels are on, stay empty
- On a tight form whose sections print their labels on different sides (under the fields in one part, over them in another), the labels of the smaller section can stay empty
- Scripts are listed, never run. When a script builds field names at run time, the dependency is marked "unknown, see script"
- Round option buttons drawn on the page (not as form fields) are not read as check boxes. Check boxes are read only on pages whose text is set upright
- A check box without a label can change the order of words in a block that is read as running text
- Only a cross, a check mark with its short leg on the left, one slanted line, a letter `X`, a check sign or a dark fill tick a box. A tick drawn as a filled outline or with curves, a check mark with a hook or with a very steep long leg, and a cross drawn far off the middle of its box are read as other ink: the box is unsure among other boxes and is no box alone. Hatching with lines very close together (closer than about a fortieth of the text size) can be read as one line
- A small square with a cross that is a button, not a check box, for example a close button, can read as ticked
- In a column of options, a box filled in black above all empty boxes of the column reads unsure, also when it is the choice
- In a column of check boxes, a box whose name stands over it or under it, not beside it, is read without its name. A note says that the box has no label
- A row of values set over a row of check boxes in the same size as the names of the boxes, at the same line distance and in line with them, is read as the first line of each name
- A head line over columns of check boxes, printed as one line with the column heads at its end, can join the first statement under it into one line. No word and no box moves
- Tables marked only by a rule at the top and at the bottom (as in many scientific papers) stay paragraphs. A note says "Possible table on page N not rebuilt" with the reason
- A header row of several lines is found by bold text or font size, not by its fill color alone
- A column title drawn as an icon is not read. Its cell stays empty and a note under "Not read" names the cell. On a page that draws more than 8,192 curved or slanted shapes the icons past them are not found. The table then notes that the drawings were looked at only in part. An empty cell of the first row that is struck out with a cross is named in the same way
- An item table with one row is read as lines: the header row in one line, then the position, the description, the quantity and the price of the row in order. It is not rebuilt as a table
- A word space is left out where a file prints a line in pieces and starts each piece where the space before it starts, in two places of the line or more. A piece that starts inside the space keeps it. A line with only one such place keeps the space, also when no gap is printed there
- Some line breaks are joined: lines of verse with five words or more, two-line blocks that are aligned right, label pairs and lines like "Suite 200 of the / Old Mill Building". No text is lost
- Tables on pages with form fields and tables inside pictures are not rebuilt
- Without local vision (see above), a page without a text layer is rendered and listed as needing vision. Its text is not read. The Windows build has no vision in this release
- A page render cannot stop in the middle of a page. A page whose pictures would take too much memory is not rendered, and the output says so
- A small picture in a corner or in the top or bottom band is taken as a logo, even when it shows content. It is listed with its box, but not marked as needing vision
- A QR code with a logo over more than about 15 % of its area cannot be read. The error correction does not reach that far
- Aztec codes in scans, and codes turned by an angle other than a quarter, are read less well than codes that are drawn straight. Micro QR Code is looked for but not tested
- EAN-8, UPC-E and MaxiCode are not read. The first two give too many false hits, the last one can take minutes on a small picture
- Codes are read as text or bytes. What a ticket, a payment or a boarding pass code means (EPC QR, Swiss QR bill, UIC 918, IATA BCBP) is read in a later version
- A code drawn as one outline path, not as squares or bars, is only found when its page is rendered for vision
- Codes in scans are read from the page render at 144 dpi only. A code whose modules are finer than about 2 pixels at 144 dpi is not read. An invoice QR code of about 20 mm still has about 2.3 pixels a module there
- When the decoder runs past its time on one file, Rezzer starts a new worker, so later files are not held up. When two such calls still run, later files wait for them. Those files name the pages without codes in an info note
- Without an output directory, a page that draws more than 1,000 pictures is not rendered to look for codes. The output says so
- Equal pictures are found by all of their data. Two copies of one picture with different compression get a file each, and so do two copies in their own objects after the first 65,536 picture objects of a file. A stencil mask drawn in two colors is one picture
- At a low memory limit (256 MiB) a large file like the NIST report with 492 pages is not read, and the output says which limit was hit
- The text parser holds about 2 KB for every page of the file. When that does not fit in the memory left after the objects of the file (for example 100,000 pages with their own content streams at a 512 MiB limit), the text is not read and the output says so
- A word split by a normal hyphen at a line end keeps its hyphen ("adip-iscing"). Rezzer cannot tell a break hyphen from a real one, so it keeps both. A soft hyphen is different: it joins the word (see "Structure")
- A font that writes its normal hyphens as soft hyphens, but only at line ends, with no such hyphen inside a line on the same page, can make two words one (`Quill-` at a line end and `and ink` on the next line read `Quilland ink`)
- In a ruled table without tags, a cell of two lines can be read as two rows. A word that a soft hyphen breaks there stays in two parts
- Paragraphs marked only by an indent of their first line, with no space between them, stay one paragraph with line breaks (as in LaTeX two-column papers)
- On an invoice of two pages, a footer is a running footer only when its lines are cut into the same columns on both pages. When the body text of one page runs across the gap between two footer columns, the footer of that page is cut differently. It is then read column by column as normal text, and a note under "Not read" says that blocks side by side were read one after the other
- A legend of footnotes that stands at the foot of both pages of a two-page form is taken as a running footer. Its text is kept, but the markers above stay text and do not link to the footnotes
- A label over a boxed amount and a label over a boxed date in the same column are read first, before both values. The values keep their separators
- On a form page, a block of two text columns can be read in bands across both columns, with each printed line as its own paragraph (the directions on the front of the SF 1199A form)
- When a file is too large for its time limit, the pages Rezzer has no time to lay out are written as plain lines. Headings, lists, tables and columns are not found there, pictures are not listed and links are not attached. When page 1 is among them, the title and the date of the file are not looked for on it. A note under "Not read" names these pages and says so
- A block in columns that a table finder looks at and does not read as a table stays the paragraphs, headings or lists it reads as. The lines of a paragraph are joined as in any paragraph and it gets no picture. A note under "Not read" says why it is no table, and the JSON marks its region `unsure`
- A region that no kind is clear for is kept as plain lines, not read as a table or as pairs. With `--notes full`, the note under "Not read" names each one that holds more than one piece of text
- Rows of a small table that stand far apart can be cut into regions of one line each. They are then written as one `text` block in their columns, not as a table
- In such a `text` block a value set larger than its label can end out of line with it. The start of each piece is in its true column
- A value on two lines under one label, in a row of labels over their values, can be cut: when its second line stands lower than the rows, that line is a paragraph after the table
- A label that names two boxes in one row, like street and house number, pairs only with the first box. The value of the second box stays apart as plain text
- A different unit right of each box in a column of fields can be taken as the label of its box
- Justified columns side by side in a file that draws each word on its own can be read across the gap between the columns, line by line
- A row of numbers inside a paragraph, or a row right under a paragraph in three columns, can be joined into that paragraph
- A region kept as laid out inside a frame with round corners, or under a highlight or another markup annotation, keeps its picture in the list of pictures that need vision, even when its text is read whole
- Column titles that are whole numbers but do not count by one (`2020 2024`) are read as a row of values, not as a header
- An amount with its currency as a word is known for EUR, USD, CHF and GBP only
- Drawn rows that each hold two full lines are read as two rows each
- A note under the last row of a table of items without rules, where a second line of that row would stand, reads as part of the first cell of that row
- A table without rules whose columns hold words can read as one paragraph in row order
- A footer of blocks side by side reads row by row when all its other blocks are shorter than a paragraph that wraps beside them
- A bold label over an address without a name line (`Delivery address` over a street and a town) reads as the first line of the address. It stays bold, but it is no heading
- A word set in two styles with a capital inside can get a space (`Mc Donald` when the second part is larger)
- The overview counts paragraphs only. A region kept as laid out is not in that count
- When the object layer cannot be read, Rezzer falls back to hayro for the text and says so in the output. Annotations, forms, scripts and signatures are then not read
- Revision diffs count the first save of a linearized file as one save
- No public test file was found for annotation replies, `AFSimple_Calculate`, `AFPercent_Format`, a field with the required flag or table header scope. These parts follow the format specification but are not proven on a real file

## How it is tested

The corpus has 43 PDF files. Most come from the test suites of pdf.js, qpdf, PDFBox, py-pdf, pdfplumber and Mustang. The others come from the IRS, the National Archives, the USGS, NIST and arXiv. One is our own print of a web page from Chrome. 41 of them are in the repository. The two large ones (NIST and arXiv) are fetched by a script.

Extreme cases that were held, at the default limits unless a limit is named. Figures from the release build. The case of 100,000 pages is measured as the speed below. The other cases were measured on 2026-10-21 with the development version before the layout engine:

- A content stream of 1 MB that unpacks to 1 GiB: the page is not read, the other page is, peak memory 9 MiB
- An object stream of 1 MB that unpacks to 1 GiB: the file is refused, peak memory 73 MiB
- A picture of 40,000 by 40,000 pixels on a page that needs vision: not rendered, peak memory 7 MiB
- 100,000 pages that share one content stream of 40 lines, with a time limit of 2 seconds: the read ends after 1.96 seconds, the whole run with its output after 2.0 seconds. It keeps the text of the 3,378 pages it read (2,981 laid out, 397 as plain lines) and names the first page it did not read, peak memory 465 MiB
- A script of 64 MiB: listed without its text, peak memory 124 MiB

Speed: the NIST report SP 800-53 revision 5 (6.1 MB, 492 pages) reads in 1.25 seconds with a peak memory of 247 MiB. Median of 3 runs with `--no-cache`, on an Apple M5 (Mac17,3, 32 GB, load average 3), release build (cargo profile release) of Rezzer 0.1.0, 2026-11-14.

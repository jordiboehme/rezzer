---
name: rezzer
description: How to read what Rezzer returns and when its vision option is worth it. Read it before you look at a picture from a Rezzer result or ask Rezzer for vision.
---

# Rezzer

Rezzer reads a file and returns what it knows as Markdown with frontmatter. Over MCP you call the `rez` tool. On the command line you run `rezzer read`, and the options are flags there, for example `--vision`, `--page` and `--sections`.

## Read first, without vision

Call `rez` with the file and no `vision`. In most cases the Markdown is the answer. Text, tables, formulas, comments and codes read from pictures are already in it.

- Do not look at a linked picture with your own vision when the text already holds its content.
- Never look at a picture marked `:status[No vision needed]{grey}`. It is a logo, a code that Rezzer read or a picture repeated on many pages. The note after the marker says which: "logo", "code read" or "repeated on 12 pages".
- A picture marked `:status[Read by model]{blue}` was read by Rezzer's local model. The reading is right below it.
- Only a picture marked `:status[Needs vision]{yellow}` may hold content that is not in the text.
- An ID like `page-2-region-1` is a picture of text that Rezzer kept as laid out. Its text is already in the Markdown. Look at such a region only when the layout itself matters.

## When a second step is worth it

Take a second step only when the answer depends on a picture marked `:status[Needs vision]{yellow}` and its content is not in the text. Examples are a chart, a diagram or a scanned page. If the answer does not depend on it, answer from the text and stop.

The `rez` result lists in `needs_vision` the IDs of all pictures and regions that still need vision. The Embedded section has a table "Pictures that need vision" with each ID and its file. When a vision run left a part out on purpose, it also has a table "Parts the vision run left out" with each part and why, for example a logo or a picture on a scanned page that was read as a whole. Picture files exist only when you set `output_dir` (`-o` on the command line). Without it the table says "not extracted".

- If `rez` lists the `vision` option, call `rez` again on the same file. Set `vision` to a list of only the IDs you need, for example `page-3` and `page-7-pic-2`. The second call returns the whole document again. Note that `page` there is the page of the answer, not a page of the file. To keep the answer short, set `sections`, or follow the paging line at the end of each page of the answer until you find the reading. The IDs in `vision_read` in the result show which pictures the model read.
- If `rez` does not list the `vision` option, the local model is not installed. Look at the picture file yourself (read the file again with `output_dir` to get it), or tell the user that `rezzer model pull` in a terminal turns on local vision.
- On the command line there is no tool list. Run `rezzer model status`. Vision works only when it shows both "Vision model: installed and verified" and "This build has vision: yes". Write the IDs with an equals sign, for example `--vision=page-3,page-7-pic-2`, or put the file path first. Otherwise the path is taken as the value.

Rules for the `vision` option:

- Do not ask for `all` unless the task is a full transcription of the file. It reads every picture, chart and table, and each one takes 10 to 30 seconds.
- `needs` reads every part that is still marked `:status[Needs vision]{yellow}`, regions of text included. Use it only when the task needs all of them.
- A page ID such as `page-3` reads every picture, table and diagram of that page. On a scanned page it reads the page.
- Do not ask again for a picture that is already marked `:status[Read by model]{blue}`.
- Vision reads PDF pages and the PDF attachments of a mail. It does not read other pictures, for example in an HTML page or in the body of a mail. When you ask for such a picture, an info note says that it was not read. Look at its file yourself.

## Vision from the start

Set `vision` in the first call only in two cases:

- The file is a scan, for example a scanned PDF with no text in it. Use `needs`.
- The user asks for everything in one run. Use `needs`, or `all` for a full transcription.

A vision call takes 10 to 30 seconds for each picture or page. Rezzer reports progress while it works and runs one vision job at a time. Wait for the result and do not send the same call again.

## How to read the output

### Frontmatter

- `completeness` is `complete`, `partial` or `failed`.
- `losses` is the number of things Rezzer could not read. The Not read section lists them.
- `format` is the format Rezzer found in the file content.
- After a vision run only: `vision_model` names the model, `vision_read` counts the pictures and pages it read and `needs_vision` counts the pictures that still need vision.

### The result of `rez`

- `status` is `complete`, `partial` or `failed`.
- `pages` is the number of pages of the answer. A long answer ends with a line like "Page 1 of 3. Call rez again with page: 2 for the next page."
- `needs_vision` is the list of IDs that still need vision. In the frontmatter the same key is a count.
- `vision_read` lists the IDs of the pictures and pages the model read. A page with several pictures counts only when the model read all of them in the same call, so a retry of one part leaves the page out. A picture that you named by its own ID counts too, even when it needed no vision. A table that Rezzer read from the file is no picture, so its reading adds no ID here. `vision_failed` lists each part it could not read with its `id` and `reason`. To try a part again, put its `id` in `vision`.
- When the model fails on a part that needs no vision, for example a table that Rezzer read from the file, the result stays `complete`. The loss is an info note and says that nothing of the file is missing.

### Markers

Each picture carries one of three markers: `:status[Needs vision]{yellow}`, `:status[Read by model]{blue}` or `:status[No vision needed]{grey}`. The overview at the top counts each kind.

### Model readings

- A model reading sits in a quote block right below its picture. It starts with `:status[Read by model]{blue}` and a line like "Read by a local model (name), certainty 0.82. This is a reading, not the file's text."
- A reading is not the file's text. When you use it, say that a local model read it. Text that Rezzer read from the file is the better source.
- Certainty goes from 0 to 1. Treat a reading below 0.5 as a guess. It also gets an `uncertain` loss.
- Diagrams come as Mermaid. A table in a reading comes as a Markdown table when each of its rows has the cells of its header. Otherwise it stays text. The link to the picture stays.
- On a scanned page the model's headings, paragraphs and tables are the page content. The marker stands on the first block and on each heading and table.
- A table that Rezzer read from the file keeps its values. The model's table goes beside it, followed by "Cells that differ:" with the row, the column, the text layer value and the model value. Trust the text layer value and mention the difference when it matters.

### Not read

The Not read section lists everything Rezzer could not read, with the place and the reason. Nothing is left out without a note. The reasons:

- `unsupported`: Rezzer cannot read this kind of content, or the model could not read the picture. A vision ID that does not exist is also listed here.
- `damaged`: the file is broken at this place.
- `limit`: a limit stopped the read, for example time, size or memory. A model call that ran too long or was cancelled is listed here too.
- `encrypted`: the file or a part of it is encrypted. Give the password in `password`.
- `not_implemented`: Rezzer does not have this feature yet. The Markdown shows it as "not implemented".
- `uncertain`: a fact was guessed and not read from the file, or a model reading has a low certainty.
- `internal`: an error in Rezzer or in the model, not a fault of the file. The Markdown shows it as "internal error".

### Formulas

A spreadsheet comes as value tables. The Logic section lists the formulas with their cells. Set `math` to false to leave out the LaTeX form of the formulas.

### Parts

With `output_dir`, Rezzer also writes the Markdown to that folder. A document larger than `part_size` tokens is written as a main document plus part files. The result returns the main document and lists the part files in `parts`. Open a part only when you need it.

## Folders, mail and archives

A file comes back as one document. Files inside a file, for example the attachments of a PDF, are listed in the Embedded section.

A folder or a ZIP archive needs `output_dir`. Then `rez` starts a job that converts it into that folder and answers at once with a `job_id`. Follow the job with `job`. It can wait up to 50 seconds for the end of the job. Read the result with `overview`, `list` and `read`, each with the same `output_dir`. They also work while the job runs and show what is done so far. A job runs without vision: `vision` applies to one file only. On the command line `rezzer convert` converts a folder, a ZIP archive or an mbox file into a folder, and `rezzer overview` and `rezzer list` show the result.

A mail file (EML, Apple Mail EMLX or mbox) given by `path` comes back as the mail with its attachments as sections. The IDs of an attachment's pictures start with its prefix, for example `att1-page-3` for page 3 of the first attachment. Use these IDs in `vision`. With `format` set to json the result is the model of the mail itself, without its attachments. With `output_dir` each mail and each attachment is written as a file of its own, and the result names the mail files. Then `vision_read` and `vision_failed` stay empty: the readings are in the mail and attachment files. On the command line rezzer read with the output folder and an address reads one document of a converted folder.

## Limits

- Size: a file given by `path` may be up to 2 GiB. A file sent inline as `file` may be up to 32 MiB. Give a large file by `path`.
- Time: reading a file stops after 120 seconds. Vision has no total time limit, but the reading of one page, one picture or one piece of a large picture stops after 5 minutes and that part gets a `limit` loss.
- `page_tokens`: an answer longer than 20000 tokens comes in pages. Ask for the next page with `page`.
- `part_size`: the largest part in tokens when Rezzer writes files, 10000 by default.
- The user can change these limits in Rezzer's config file (`max_file_bytes`, `max_inline_bytes`, `max_time`, `page_tokens` and `part_size`).
- A `partial` result is correct for what it holds, but something is missing. The Not read section says what and why. Do not guess the missing part: tell the user it is missing. On the command line a partial read ends with exit code 2.
- A `failed` result has nothing to use. Its message says why.

```
.pdf   ━━━━━━━━━━┓                           ◆───◆
                 ┗━━━━━━━━━━━┓              ╱ ╲ ╱ ╲
.xlsx  ━━━━━━━━━━━━━━━━━━━━━━╋━━━━━━━━━━━▶ ◆───◆───◆
                 ┏━━━━━━━━━━━┛              ╲ ╱ ╲ ╱
.dxf   ━━━━━━━━━━┛                           ◆───◆

░░░░░░╗ ▒▒▒▒▒▒▒╗▓▓▓▓▓▓▓╗███████╗███████╗██████╗
░░╔══░░╗▒▒╔════╝╚══▓▓▓╔╝╚══███╔╝██╔════╝██╔══██╗
░░░░░░╔╝▒▒▒▒▒╗    ▓▓▓╔╝   ███╔╝ █████╗  ██████╔╝
░░╔══░░╗▒▒╔══╝   ▓▓▓╔╝   ███╔╝  ██╔══╝  ██╔══██╗
░░║  ░░║▒▒▒▒▒▒▒╗▓▓▓▓▓▓▓╗███████╗███████╗██║  ██║
╚═╝  ╚═╝╚══════╝╚══════╝╚══════╝╚══════╝╚═╝  ╚═╝
```

# Rezzer

**Rez your files into knowledge.**

[![License: MPL-2.0](https://img.shields.io/github/license/jordiboehme/rezzer)](LICENSE)
[![Status: early](https://img.shields.io/badge/status-early-orange)](#status)
[![Works best with Crystalline](.github/badges/works-best-with-crystalline.svg)](https://github.com/jordiboehme/crystalline)

Greetings, program.

Rezzer is a knowledge extraction pipeline for AI agents. It reads your files and finds what they know: structure, metadata, facts, intent and the logic behind them. It hands that over as Markdown an agent can learn from and a person can read. Use it to understand a file or to add it to a knowledge base.

It's not a converter that dumps plain text. A spreadsheet is more than its values. A contract is more than its words. Rezzer keeps the formulas, the comments, the tracked changes and everything else that tells what a file means.

One Rust binary. It runs locally as an MCP server and a CLI on macOS, Linux and Windows. Your files never leave your machine. And yes, Rezzer is an MCP. The friendly kind. It reads your files and gives the knowledge back to you.

## Status

Early. The foundation is in: the pipeline, the document model, the renderer, the CLI and the MCP server. Rezzer 0.2.1 reads plain text in any encoding, Markdown, CSV, spreadsheets (XLSX, XLSM, XLSB and ODS), PDF, HTML pages and mail. For spreadsheets you get the values and the logic behind them: formulas, inputs, results, names and dependencies. Rezzer finds the tables, headers and titles inside a sheet, can write each row as a record and can read only the sheets you pick. For PDF you get the text in reading order with its tables, the outline, annotations at their passage, form fields with their calculations, scripts, signatures and revisions. For HTML you get the main content without menus and footers. For mail Rezzer reads single mails, mbox files, Maildir folders and Apple Mail mailboxes, with threads and attachments. Rezzer also reads whole folders and ZIP archives. PDF reading is better than in 0.1.0. If you turn it on, a local vision model reads scanned pages and pictures in PDF files, also in the PDF attachments of a mail (see [Local vision](#local-vision)). Release 0.2.2 improves the PDF reading further. After that come PowerPoint, Word and EPUB, and dates and titles in more languages. Star the repo if you want to see it rez.

## Try it

### Install

With Homebrew on macOS and Linux:

```sh
brew install jordiboehme/tap/rezzer
```

Or download the archive for your system from the [latest release](https://github.com/jordiboehme/rezzer/releases/latest):

- Linux: `rezzer-v<version>-linux-amd64.tar.gz` or `rezzer-v<version>-linux-arm64.tar.gz`. The binary is static and runs on any distribution.
- macOS: `rezzer-v<version>-macos-arm64.tar.gz` (Apple silicon) or `rezzer-v<version>-macos-intel.tar.gz`. The binary is signed and notarized.
- Windows: `rezzer-v<version>-windows-amd64.zip` or `rezzer-v<version>-windows-arm64.zip`. The binary is not signed yet, so SmartScreen may ask once before it runs.

Each archive has one folder with the binary (`rezzer`, or `rezzer.exe` on Windows), the license and this README. `THIRD-PARTY-NOTICES.txt` in the same folder lists the licenses of the third-party code inside. Put the binary somewhere on your `PATH`.

### Build from source

You need Rust (rustup picks the right version from `rust-toolchain.toml`).

```sh
git clone https://github.com/jordiboehme/rezzer
cd rezzer
cargo install --path crates/rezzer
```

### Check a download

Download `SHA256SUMS` and `SHA256SUMS.sigstore.json` from the same release. Then check your archive against the checksums:

```sh
sha256sum -c SHA256SUMS --ignore-missing          # Linux
shasum -a 256 -c SHA256SUMS --ignore-missing      # macOS
```

On Windows, run this in PowerShell and compare the hash with the line for your archive in `SHA256SUMS`:

```powershell
(Get-FileHash rezzer-v<version>-windows-amd64.zip).Hash.ToLower()
```

The checksum file is signed with [cosign](https://github.com/sigstore/cosign) in GitHub Actions. No key is needed: the signature says which workflow made it. A release is made from `main` when a new version is merged, or from a version tag. The pattern below accepts both. Check it with cosign 3 or newer:

```sh
cosign verify-blob --bundle SHA256SUMS.sigstore.json \
  --certificate-identity-regexp '^https://github\.com/jordiboehme/rezzer/\.github/workflows/release\.yml@refs/(tags/v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?|heads/main)$' \
  --certificate-github-workflow-repository jordiboehme/rezzer \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  SHA256SUMS
```

You can also check where a file was built with the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify rezzer-v<version>-linux-amd64.tar.gz --repo jordiboehme/rezzer
```

Each release also has an SBOM per platform. [SECURITY.md](SECURITY.md) lists the files.

### Use it

Read a file:

```sh
rezzer read notes.md              # Markdown with OKF frontmatter to stdout
rezzer rez budget.xlsx -o out/    # writes out/budget.xlsx.md (rez is short for read)
rezzer read data.csv --json       # the document model as JSON
rezzer read calc.xlsx --sections logic   # only the formulas and what they read
rezzer read report.xlsx --table-style records   # each table row as one list item with its headers
rezzer read book.xlsx --sheet Summary --sheet '#3'   # only these sheets, by name or position
rezzer read form.pdf --notes full   # every note, also those that only say how a part was read
rezzer read scan.pdf -o out/      # also writes pages that need vision to out/scan.pdf.assets/
rezzer read big.pdf -o out/       # a large file becomes out/big.pdf.md plus parts in out/big.pdf.parts/
rezzer read locked.pdf --password-stdin < password.txt   # the password comes from stdin, never from the command line
rezzer convert docs/ -o out/      # a whole folder becomes Markdown files with overviews in out/docs/
rezzer overview out/              # the overview of what was converted, with what could not be read
rezzer list out/ docs             # the files and folders of docs/, each with its address
rezzer inspect mystery.bin        # what is it, how sure, which reader
rezzer formats                    # what this build can read
```

With `-o`, `--part-size` sets the largest part in tokens. The default is 10000. With a larger value, parts can fail Crystalline's size check. Rezzer only replaces or removes files it wrote for the same source. A file of yours in the way stops the run with a message. The output of another file with the same name and other content stops it too. So does a name that differs only in letter case (`Notes.pdf` and `notes.pdf`) on a file system that ignores case, like the macOS default. Windows file systems ignore case too. Write such files to different folders. On Windows Rezzer changes the names it makes from the file name when Windows cannot write them. A character like `:` or `?` becomes `_`, and so does a device name like `CON`. A name may not end in a dot or a space on Windows, so the dots and spaces at its end become `_` too. Such a name also gets a short hash. The `resource` in the frontmatter keeps the original name. A part is never named like a Windows device such as `con`, on any system. On macOS and Linux Rezzer never follows a link inside the output folder. It opens each folder there once, so a folder that someone swaps for a link during a run cannot send files elsewhere. On Windows this is a known limit: such a swap during a run can still send files to the folder the link points to.

Use it from an agent (Claude Code shown, any MCP client works):

```sh
claude mcp add rezzer -- rezzer mcp
```

The agent then has seven tools: `rez` reads a file (by path, or sent along as a `data:` URI) and converts a folder or a ZIP archive as a job, `job` tells how a job goes and can stop it, `overview` shows what a converted collection holds, `list` lists its files and folders with their addresses, `read` reads one converted file by its address, `inspect` takes a quick look and `formats` lists what Rezzer can read. A file sent along may be up to 32 MiB (`max_inline_bytes` in the `[limits]` of the config file). Give a larger file by path. Long results come in pages. `rez` also takes a `password` for a protected PDF, an `output_dir` to write the Markdown and its pictures to a folder, `part_size` for the largest part, `table_style` for records, `notes` for how many notes you get and `sheets` to pick sheets. With `output_dir` a large document is written as a main document plus parts, and `rez` returns the main document.

Exit codes: 0 when everything was read, 2 when parts could not be read (the output says which), 1 when the read failed.

The config file is `~/.config/rezzer/config.toml`. When `XDG_CONFIG_HOME` is set to a full path, it is `$XDG_CONFIG_HOME/rezzer/config.toml`. On Windows it is `%USERPROFILE%\.config\rezzer\config.toml`.

Its `[read]` table sets your defaults for reading, for example `table_style = "records"` or `notes = "full"`.

Notes cost your agent tokens, and many of them only say how Rezzer read a part. So by default (`--notes brief`) Rezzer leaves those out. Where it leaves out rows of "Not read", one line there says how many. Every note that touches a value or says that something is missing stays where it is. `--notes full` shows all notes. `--notes none` shows no notes and says so in one line where it leaves something out. The frontmatter and `--json` are the same at every level.

### Local vision

Some parts of a file hold no text: a scanned page, a photo, a chart or a diagram. Rezzer can read them with a vision model that runs on your machine. Vision is off until you turn it on, and nothing is downloaded without `rezzer model pull`. In this release vision reads PDF files and the PDF attachments of a mail. It does not read other pictures, for example in an HTML page or in the body of a mail. When you ask for them, the output says that they were not read.

```sh
rezzer model pull                 # shows the model files and their licences, then downloads them (about 3.6 GB)
rezzer model status               # says whether the model is installed and verified
rezzer read scan.pdf --vision     # reads what Rezzer cannot read itself
rezzer read report.pdf --vision=page-3,page-7-pic-2   # reads only these parts
```

`rezzer model pull` first lists the four model files with their size, licence and source. Then it asks you to accept the licences. All four are Apache-2.0. `--yes` accepts them without the question. The list is still printed. The files go to the folder that `rezzer model path` prints. `rezzer model verify` checks them against their SHA-256 sums, and `rezzer model remove` deletes them.

`--vision` alone reads what Rezzer cannot read itself (`needs`). `--vision=all` reads every picture, chart and table. A list of IDs reads only those parts. The IDs are the ones in the output, like `page-3` or `page-7-pic-2`. A part the model could not read is named like `page-3/table-1`, and you can ask for that ID again. In a mail the IDs of an attachment start with its prefix, like `att1-page-3`.

What the model reads stays apart from the text of the file. Each reading is marked "Read by a local model" with the model name and its certainty. A picture or chart gets its reading right below it. A diagram comes as Mermaid. A table in a reading comes as a Markdown table when each row has the cells of its header. Otherwise it stays text. A table that Rezzer read itself keeps its values: the model's table goes beside it with a list of the cells that differ. When the model gives no valid table, its text is kept and a note says so. On a scanned page the model's text becomes the text of the page. A part the model could not read is listed under "Not read" with the reason.

Each picture or page takes 10 to 30 seconds. A watchdog stops the reading of one page, one picture or one piece of a large picture after 5 minutes (`call_timeout_secs` in the `[vision]` table of the config file). It does not cover the search for the text regions on a scanned page. While the model takes in the picture, it cannot be stopped: the watchdog stops it when that step is done. Before the model loads, Rezzer checks the memory: a read needs about 5 GB. On Linux it checks the memory that is free. On macOS it checks the memory built into the machine, so the check passes even when other programs use much of it.

Over MCP, `rez` has a `vision` option with the same values. It is listed only while the model is installed and verified, and the server updates its tool list when that changes. The server also serves a skill (`skill://rezzer/SKILL.md`). It tells the agent how to read Rezzer's output and when vision is worth the time. `rezzer skill` prints the same text, for agents that use the command line.

The macOS and Linux builds have vision. The Windows build has no vision in this release.

## Why

Ask an agent to read a `.docx`, an old `.xls` or a PDF form and watch what happens. It writes a Python script, installs a library, tries again and in the end gets a wall of text. The tables are broken, the formulas are gone and the comments never made it. Next session it does the same thing again. Groundhog Day, but with `pip install`.

Rezzer replaces that with one tool that knows the formats. The agent asks for a file and gets back the knowledge in it. Every time, the same way. No Python environment, no JVM, no "let me try another library".

## How it works

```mermaid
flowchart LR
    F[File] --> D[Detect]
    D --> R[Read]
    R --> M[Model]
    M --> E[Enrich]
    E --> W[Render]
    W --> O[OKF Markdown]
    M -.-> J[JSON]
```

1. **Detect:** Rezzer looks at the content, not at the file extension. A CSV saved as `.txt` is still a CSV.
2. **Read:** one reader per format fills Rezzer's document model. Readers never write Markdown themselves. The spreadsheet reader also folds copied formulas into patterns, tells inputs from results and builds the dependency graph.
3. **Model:** the content as blocks (sections, headings, tables, lists, pictures) plus layers for what lies beneath: formulas and dependencies, graphs, timelines, comments, annotations and embedded objects. Anchors tie every comment to its passage and every formula to its cell. The model also lists what couldn't be read, and why.
4. **Enrich:** steps that work the same for every format: check that every anchor points somewhere, detect the language, write an overview.
5. **Render:** one renderer writes Markdown with frontmatter in the [Open Knowledge Format](https://okf.md) (OKF). Graphs become Mermaid. The model is also available as JSON.

A new format means one new reader. The rest of the pipeline stays the same.

## What you get

- **Structure:** headings, sections, lists, footnotes and cross references stay what they are. Tables become real Markdown tables, merged cells included.
- **Metadata:** title, authors, dates, revisions, keywords and custom properties go into the frontmatter. Values keep their type: a date stays a date, 9 % stays a percentage.
- **Frontmatter ready to import:** besides a `rezzer` tag, the tags come from the file: its format, the kind of document, its own keywords and its file system tags (Finder tags on a Mac). Each date says how sure it is: from the document itself or only from the file system. A downloaded file says where it came from. The description is the document's own, or plain facts about it.
- **The logic behind the content:** every format has a layer that tells how it works. Rezzer reads it and shows it as tables and graphs:
  - Spreadsheets: the tables, header rows, titles and totals inside each sheet, formulas with the cells they read, inputs with label and unit, results, named ranges, number formats, validation rules, data tables
  - PDF forms: which field is calculated from which, in what order, with what format
  - Documents: fields, cross references, mail merge sources, embedded data
  - Mail and web: reply threads, link graphs, structured data
- **An overview as data:** what the file is, its parts, inputs and results, dependencies, who changed what and when. Your agent turns that into sentences if it needs them. Rezzer doesn't guess what things mean: it states what it can prove from the file.
- **Comments and changes:** comments with their replies, tracked changes and PDF annotations stay attached to their passage, with author and date.
- **Engineering sheets:** long formula chains, dynamic arrays, `LET` and `LAMBDA`. Hundreds of copied formulas fold into a few patterns. There's no limit on the number of formulas.
- **Diagrams as Mermaid:** dependencies, charts, threads and trees become Mermaid blocks an agent can read and reason about.
- **Pictures:** images are extracted to files and marked in the text with their caption and position. A multimodal agent can look at them.
- **Honest gaps:** if Rezzer can't read a part, the output says what, where and why. No silent gaps.
- **Provenance:** every result says where it came from: original path, checksum, source date and which reader was used.
- **Source archive (optional):** point Rezzer at an archive folder and it keeps a read-only copy of every source. The same content is stored once and a changed file becomes a new version.
- **Evidence on demand:** the frontmatter cites the archived source as `rezzer://sha256/<hash>/<name>`. Ask Rezzer for that reference and it hands out the original. Every piece of knowledge links back to its evidence.
- **Big documents:** a large document becomes a main document with linked parts. Each part is small enough for one tool answer. A PDF is cut at its chapters, a workbook at its sheets and a long table at row borders. Without an output folder the MCP tool returns long results in pages. Output is always UTF-8.

## Example

A workbook with tunnel design calculations from the test corpus comes out like this. The command was `rezzer read tunnel_design_calculations.xlsx --no-math`. The output is shortened and the format may still change:

````markdown
---
type: source
title: "tunnel_design_calculations.xlsx"
description: "XLSX, 4 sheets, 2026-08-24. 4 tables, 86 formulas."
resource: "/home/me/projects/tunnel/tunnel_design_calculations.xlsx"
tags: ["rezzer", "xlsx"]
generated: { by: rezzer/0.2.1, at: 2026-10-26T14:04:36Z }
source_date: 2026-08-24
temporal_confidence: explicit
status: stable
source_sha256: "efab83e86b0294f631b0ed072adcbfe953def83a9fb7652a2618408715080cdc"
source_size: 20090
file_created: 2026-10-22T14:15:20Z
file_modified: 2026-10-22T14:15:20Z
format: xlsx
detected_by: "zip with [Content_Types].xml main part spreadsheetml"
reader: "sheet/0.2.1"
completeness: complete
losses: 0
authors: ["openpyxl"]
language: "en"
created: "2026-08-24T17:20:00Z"
modified: "2026-08-24T17:24:13Z"
---

# tunnel_design_calculations.xlsx

## Overview

| Part | Kind | Size | Role | Reads from |
| --- | --- | --- | --- | --- |
| Design_Basis | sheet | 5 regions |  |  |
| Structural_Lining | sheet | 24 rows x 2 columns, 7 regions | result |  |
| Ventilation | sheet | 6 regions | result |  |
| Drainage | sheet | 10 rows x 2 columns, 7 regions | result |  |

- Sheets: 4
- Formulas: 86
- Patterns: 1
- Parameters: 65
- Results: 9
- Last changed: 2026-08-24T17:24:13Z

## Ventilation

### LONGITUDINAL VENTILATION DESIGN CHECK

Method: traffic-based CO dilution (IRC:SP:91) + Kennedy's critical velocity for smoke control (A2)

### INPUTS

Label and value pairs A5:C17:

- Tunnel length, L: 800 m (B5)
- Tunnel diameter, D: 10 m (B6)
- Design-hour traffic volume: 1200 veh/hr (B7)
- Heavy diesel vehicle share: 0.1 fraction (B8)

## Logic

### Ventilation

#### Formulas

| Cells | Count | Formula | Reads | Role | Value |
| --- | --- | --- | --- | --- | --- |
| B24 | 1 | `=B7*B8` | B7, B8 | intermediate | 120 |
| B25 | 1 | `=B7*(1-B8)` | B7, B8 | intermediate | 1080 |
| B26 | 1 | `=((B25*B9)+(B24*B10))*(B5/1000)/3600` | B25, B9, B24, B10, B5 | intermediate | 2.24 |
| B27 | 1 | `=(B11*(28/24.45))/1000` | B11 | intermediate | 0.114519427 |
| B28 | 1 | `=B26/B27` | B26, B27 | intermediate | 19.56 |
| B32 | 1 | `=(9.81*B12*1000/(B13*B14*B15*B20))^(1/3)` | B12, B13, B14, B15, B20 | intermediate | 2.184635247 |
| B33 | 1 | `=MAX(B29,B32)` | B29, B32 | intermediate | 2.184635247 |
| B34 | 1 | `=IF(AND(B33>=1,B33<=10),"OK","CHECK RANGE")` | B33 | result | OK |

#### Results

| Cell | Formula | Value |
| --- | --- | --- |
| B34 | `=IF(AND(B33>=1,B33<=10),"OK","CHECK RANGE")` | OK |
| B39 | `=ROUNDUP(B38/B17,0)` | 1 |
````

## Formats

Each format has its own page with what Rezzer extracts and the known limitations. The pages of the available formats also show real output and how they are tested: the test files, the hostile cases and the speed. The [format overview](docs/formats/README.md) explains each status.

✅ available · 🟡 partial · 🗓️ in development for the next release · 📝 planned, release not set yet · 🔭 later

| Format | Status | What Rezzer gets | Built on |
|---|---|---|---|
| [PDF](docs/formats/pdf.md) | ✅ | Text in reading order, tables, outline, annotations, forms with their calculations, scripts, signatures, revisions, pages that need vision, barcodes and QR codes | own reader on [lopdf](https://crates.io/crates/lopdf), [hayro](https://crates.io/crates/hayro), [rxing](https://crates.io/crates/rxing) |
| [XLSX, XLSM](docs/formats/xlsx.md) | ✅ | Tables, headers and titles inside each sheet, values, formulas with references, inputs and results, names, number formats, validation, comments, charts, pivots | [calamine](https://crates.io/crates/calamine), [formualizer-parse](https://crates.io/crates/formualizer-parse), own readers |
| [XLSB](docs/formats/xlsx.md) | 🟡 | Values, formulas with references, inputs and results, names. No styles, Excel tables or pivots | [calamine](https://crates.io/crates/calamine), [formualizer-parse](https://crates.io/crates/formualizer-parse), own readers |
| [ODS](docs/formats/ods.md) | ✅ | Tables, headers and titles inside each sheet, values, formulas with references, inputs and results, names, comments, validation | [calamine](https://crates.io/crates/calamine), [formualizer-parse](https://crates.io/crates/formualizer-parse), own readers |
| [CSV, TSV](docs/formats/csv.md) | ✅ | Delimiter, header, titles and several tables, column types, key columns, calculated columns | [csv](https://crates.io/crates/csv) |
| [Text](docs/formats/text.md) | ✅ | Any encoding, language | [chardetng](https://crates.io/crates/chardetng), [encoding_rs](https://crates.io/crates/encoding_rs), [whatlang](https://crates.io/crates/whatlang) |
| [Markdown](docs/formats/markdown.md) | ✅ | Structure and existing frontmatter | [pulldown-cmark](https://crates.io/crates/pulldown-cmark) |
| [HTML](docs/formats/html.md) | ✅ | Main content, landmarks, tables, forms, structured data, link graph | [html5ever](https://crates.io/crates/html5ever), own reader |
| [Mail](docs/formats/mail.md) | ✅ | Single mails (EML, Apple Mail EMLX) and mailboxes (mbox, Maildir, Apple Mail): senders, recipients, dates, threads, attachments read as documents of their own | [mail-parser](https://crates.io/crates/mail-parser), own reader |
| [DOCX](docs/formats/docx.md) | 📝 | Styles as structure, comments with replies, tracked changes, footnotes, fields, content controls | own reader |
| [PPTX](docs/formats/pptx.md) | 📝 | Slides, speaker notes, comments, sections, chart data | own reader |
| [ODT](docs/formats/odt.md) | 📝 | Structure, comments, tracked changes, footnotes | own reader |
| [ODP](docs/formats/odp.md) | 📝 | Slides, notes, comments | own reader |
| [DOC](docs/formats/doc.md) | 📝 | Text and structure from Word 97-2003 | [office_oxide](https://crates.io/crates/office_oxide), [anydoc](https://crates.io/crates/anydoc) |
| [XLS](docs/formats/xls.md) | 📝 | Values and formulas from Excel 97-2003 | [calamine](https://crates.io/crates/calamine), [formualizer-parse](https://crates.io/crates/formualizer-parse) |
| [PPT](docs/formats/ppt.md) | 📝 | Slides, notes and comments from PowerPoint 97-2003 | own reader, [cfb](https://crates.io/crates/cfb) |
| [RTF](docs/formats/rtf.md) | 📝 | Text and structure | [anydoc](https://crates.io/crates/anydoc) |
| [EPUB](docs/formats/epub.md) | 📝 | Chapters, table of contents, footnotes, authors with roles, series | [rbook](https://crates.io/crates/rbook) |
| [ADF](docs/formats/adf.md) | 📝 | Jira and Confluence rich text: structure, tables, code, panels, mentions, links, attachments by id | own reader |
| [CAD and engineering](docs/formats/cad.md) | 🔭 | FreeCAD, STEP, IGES, IFC, DXF, 3MF, STL, OBJ, glTF, G-code, KiCad, Gerber, OpenSCAD: units, layers, parts lists, assembly and feature trees, parameters and what drives them, PMI, nets, print settings | own readers, [stepq](https://crates.io/crates/stepq) |
| [PostScript, EPS](docs/formats/postscript.md) | 🔭 | Document facts from the header, text after that | own reader |

"Own reader" means Rezzer reads that part itself. These readers will be published as crates of their own.

Rezzer also reads a whole folder or a ZIP archive. Each file inside becomes a document of its own, and each folder gets an overview. A second run reads only what changed.

DWG and closed CAD formats like SolidWorks, Creo, NX, CATIA, Inventor or Fusion 360 come after the open CAD formats. Until then Rezzer will detect them and ask for a DXF or STEP AP242 export.

Planned after that:

| Group | Status | Formats |
|---|---|---|
| [Outlook mail](docs/formats/mail.md) | 🔭 | MSG, Outlook PST and OST |
| Lotus Notes | 🔭 | NSF mail databases |
| Calendars and contacts | 🔭 | iCalendar (ICS) and vCard (VCF): events, tasks, recurrence, attendees and contacts |
| Photos and scans | 🔭 | JPEG, PNG, TIFF, HEIC: metadata, pages and barcodes. Text comes with OCR |
| Archives | 🔭 | 7z, TAR: each file inside is read as its own document (Rezzer reads ZIP already) |
| Diagrams | 🔭 | draw.io, Visio, Lucidchart, Excalidraw |
| Design | 🔭 | Figma: frames, components, text and comments |
| [Calculation sheets](docs/formats/mathcad.md) | 🔭 | Mathcad Prime, Mathcad 12-15, SMath |
| Automation | 🔭 | PLCopen XML, Rockwell L5X, TIA Portal and TwinCAT exports |
| Plant and product data | 🔭 | P&ID (DEXPI), Asset Administration Shell, AutomationML, ReqIF, QIF |
| Lab data | 🔭 | ELN exports, ChemDraw, Allotrope, instrument files |
| Data science | 🔭 | Parquet, Arrow and Feather, Avro, JSON Lines, compressed CSV, HDF5, NetCDF, NumPy, Zarr |
| Research writing | 🔭 | Jupyter notebooks, LaTeX, BibTeX, RIS |
| Signals and parameters | 🔭 | DBC, A2L, COMTRADE, NI TDMS, FMI |
| Retro | 🔭 | WordStar, WordPerfect, Lotus 1-2-3, dBase, disk and tape images from the C64, Atari and classic Mac |

Until a reader is ready, Rezzer will detect Lotus Notes files and say what to export.

For large data sets Rezzer gives the agent the schema and a profile of all rows. A `rows` tool then fetches exactly the rows the agent needs, page by page, as a table, CSV, JSON Lines or [TOON](https://github.com/toon-format/toon).

## What sets Rezzer apart

There are good tools that turn files into text: [Xberg](https://github.com/xberg-io/xberg) (formerly Kreuzberg), [MarkItDown](https://github.com/microsoft/markitdown), [Docling](https://github.com/docling-project/docling) and [Apache Tika](https://tika.apache.org/). They are built for search and RAG: get the text out, fast and from many formats. Xberg reads over 100 formats. If plain text is what you need, use them.

Rezzer is built for knowledge, and that changes what counts:

- **The logic, not just the content.** Others give you the values of a spreadsheet. Rezzer also gives you every formula, what it reads and how the sheets depend on each other. In our tests Xberg 1.3.10 kept at most 200 formulas per sheet, as metadata only.
- **Context stays attached.** Comments with replies, tracked changes and annotations stay tied to their passage, with author and date.
- **Facts, not guesses.** No model guesses the meaning. What Rezzer states, it can prove from the file. What it can't read, it says.
- **Evidence.** Every result points back to its source, and the optional archive keeps that source.
- **One model, one renderer.** Every format goes through the same document model. The output looks the same across formats, and the model is available as JSON too.
- **Reusable parts.** Every reader Rezzer writes is a crate of its own, usable without Rezzer.

## Built from reusable crates

Rezzer ships as one binary, but it's made of crates you can use on their own:

- Format crates read one format each and have their own API. They don't depend on Rezzer.
- Small adapters map each format crate into Rezzer's document model.
- Core crates hold the model, detection, enrichment, the renderer, the archive, jobs and the MCP server.
- The `rezzer` binary only wires them together. Formats can be switched off at build time.

## Sending files to a remote Rezzer

Locally, the agent just passes a file path. When Rezzer runs on another machine (server mode), the agent sends the file in three steps:

1. The agent tells Rezzer the file name (and what it knows about the file). Rezzer answers with a one-time upload address that expires after a few minutes, and the exact `curl` command to use.
2. The agent uploads the file. Rezzer archives it and starts the conversion as a job. The answer holds the job id, the source reference and what to do next.
3. The agent asks for the job. When it's done, it gets the Markdown inline, as a download or written to a folder.

Clients that support MCP tasks can follow the job natively. All others use the job id. MCP has no standard file upload yet. When it gets one, Rezzer will support it next to this.

## Optional extras

These come as opt-in features or as a prebuilt image. The core stays small.

- **OCR in tiers.** First the PDF text layer, when there is one. For scans, pictures, charts and diagrams there is now local vision, a model that you download once (see [Local vision](#local-vision)). Next come quicker tiers for simple scans: the operating system's own text recognition, or a small local model. Everything runs on your machine.
- **A printer for your agent.** Rezzer can show up as a network printer (AirPrint and IPP). Print from your phone or any app and the document lands with your agent. Rezzer only accepts print jobs that keep their text, so a print job doesn't turn into an OCR job. First PDF, then PostScript as soon as Rezzer reads its text.

## How it fits

Rezzer is the reading part of a knowledge pipeline. The agent decides what to keep, Rezzer makes sure it can read everything first.

```mermaid
flowchart LR
    F[Files] --> R[Rezzer]
    P[Phone or app prints] --> R
    R -->|OKF Markdown| A[AI agent]
    A --> K[Knowledge base]
```

It works with any MCP client (Claude Code and others). Its output follows the frontmatter and Markdown conventions of [Crystalline](https://github.com/jordiboehme/crystalline), so the two fit together without any glue. Rezzer's output needs Crystalline 0.29.1 or later. The output folder imports into Crystalline as it is: import the folder itself, with the main documents, their parts and pictures. An attachment keeps its type in the file name, such as `.png`, `.pdf`, `.txt` or `.json`, when Rezzer can tell the type from its content. Only attachments of an unknown binary type are written as `.bin`. Crystalline does not copy those on import, and it also leaves out files over 10 MiB. Pictures, audio and video of some other types keep their type in the file name too, such as `.svg` or `.mp4`. Crystalline does not copy those on import, so the output names them without a link.

## What Rezzer is not

Rezzer reads, it doesn't search. It's not a search engine, a query language or a RAG system: no full-text index, no filters, no embeddings, no vector store. It turns your files into Markdown an agent can read and a knowledge base can import. That's where it stops.

For search, filters and recall across everything you have read, use [Crystalline](https://github.com/jordiboehme/crystalline). Import Rezzer's output there and your agents can search it, follow the links between notes and build on what they learned. Any other knowledge base or RAG system works too: the output is plain Markdown with OKF frontmatter.

## Principles

- **Knowledge first.** Structure, metadata, logic and context are the product. Plain text alone is a bug.
- **Local first.** No cloud services, no telemetry. A server mode over HTTP comes later.
- **One binary.** No Python environment, no JVM, nothing to install during a session.
- **Honest output.** When Rezzer can't read something, it says so in the output: no guessing, no silent gaps.
- **Safe by default.** Files are data, never code. Scripts and macros are listed, never run. Readers have limits on size, depth and time.
- **Self-contained.** Every reader runs inside the one binary. No LibreOffice, no Ghostscript, no helper programs.
- **Clean licenses.** Rezzer links only libraries with permissive or MPL licenses.

## Feedback and contributing

Found a file Rezzer reads wrong, or missing a format? [Open an issue](https://github.com/jordiboehme/rezzer/issues). Pull requests are welcome: [CONTRIBUTING.md](CONTRIBUTING.md) explains how to build, test and send one. Please report security problems in private, as described in [SECURITY.md](SECURITY.md).

## Support

Rezzer is free and open source. If it earned its place in your workflow, you can support or sponsor the work here:

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/V7V31T6CL9)
[![PayPal](https://img.shields.io/badge/PayPal-sponsor-blue?logo=paypal)](https://paypal.me/jordiboehmelopez)

Want to sponsor a format your team needs? [Open an issue](https://github.com/jordiboehme/rezzer/issues) and let's talk.

## License

[MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/)

*End of line.*

# HTML

Rezzer reads web pages as structure, not as a text dump: the main content apart from the page chrome, tables with spans, math, page metadata, typed entities from JSON-LD and microdata, forms with their rules and the link facts.

Status: ✅ available for HTML, XHTML and MHTML. It is part of 0.2.0.

File types: `.html`, `.htm`, `.xhtml`, and web pages saved as one file (MHTML: `.mhtml`, `.mht`). Rezzer detects the format by content, not by extension.

A file is HTML when it has an HTML doctype or its first element is `html`, `head` or `body`. A file that starts with `meta`, `title`, `base`, `link` or `div` is HTML too when its lines are mostly tags, it closes a common HTML element and it holds no Markdown, such as a mail body saved as a file. Other files that start with a tag are read as Markdown or as text, like a README that opens with a centred logo and goes on in Markdown.

Built on (versions as checked on 2026-12-17):

- Rezzer's own crate htmlparts for the document tree, with its own bounds on depth, attributes and work. It parses HTML with [html5ever](https://crates.io/crates/html5ever) 0.40.1 and XHTML with [xml5ever](https://crates.io/crates/xml5ever) 0.40.0. Rezzer carries a copy of both with a work counter, so it can stop a parser that works too long. A page that is not well-formed XML is read as HTML
- [encoding_rs](https://crates.io/crates/encoding_rs) 0.8.44 for the character encoding. Rezzer finds it by the WHATWG rules: byte order mark, the type given with the file, the `meta` element (for XHTML also the XML declaration), then the bytes themselves: valid UTF-8, else Rezzer's own guess from the bytes. The output says which one decided
- Rezzer's own crate mimeparts for MHTML archives. It reads the MIME parts with [mail-parser](https://crates.io/crates/mail-parser) 1.0.1, in a copy that finds part boundaries in linear time
- Rezzer's own crate pictureinfo for the type and the size of carried pictures. It reads the first bytes and the header of a picture and decodes no pixels
- Rezzer's own reader for the rest: the walk into its document model, landmarks, notes, entities, forms, links and pictures

## What Rezzer reads

### Structure

- Headings, lists, block quotes, code blocks with their language when the page names it
- Tables with row and column spans, their caption and their summary. Layout tables are read as the text they hold. A data table inside a table cell is flattened into its cell, and the output says so
- Figures with captions
- `details` and `summary` blocks
- Abbreviations with their full form, times with their machine value
- Raised and lowered text, ruby text with its reading
- Math (MathML), with the TeX text when the page has it. Without TeX the characters of the formula are written as code
- Notes the page marks as notes (DPUB-ARIA roles and EPUB `epub:type` words) become Markdown footnotes
- Declarative shadow roots, with each slot filled

### Main content

Rezzer finds the main content by landmarks only: the `main` element and the ARIA roles. It does not guess from text length or class names. With one clear main region, Rezzer writes it first and moves the banner, navigation, sidebars, footer, search and dialogs after it, each in its own section under "Outside the main content". When the landmarks do not show the main content clearly, nothing moves and the output says why. Nothing is dropped.

### Metadata

- Title, description, authors, language, canonical address, site name, generator, robots
- Open Graph and Twitter card data
- Published and modified time
- The address a browser saved the page from, when the page says it

### Hidden logic

- Entities from JSON-LD and microdata, with their type and relations (an article with its publisher, a blog post with its author)
- Forms: each field with type, label, value, format, rule and flags like required. The value of a password field, a hidden field and a field for a secret (like a one-time code or a card number) is withheld
- Links: internal and external, the most linked hosts, feeds and in-page links that point nowhere
- Hidden values on table cells, like a sort key, when they differ from the shown text
- Content the page hides: the `hidden` attribute and the hiding rules of the page's own style sheets. Hidden parts are left out, and the output counts them
- Scripts, frames, templates and custom elements: listed or counted where they stand, never run or loaded

### Pictures and embedded files

- Pictures the page carries (`data:` addresses and the parts of an MHTML archive) are extracted to files and listed as needing vision. Inline SVG is cleaned of scripts first
- An SVG file whose doctype holds its own declarations (`<!DOCTYPE svg [ ... ]>`) is not read yet. The output names it and keeps its alt text
- Barcodes and QR codes in carried PNG and JPEG pictures are read
- Pictures at remote addresses are never fetched. Their addresses are listed
- Audio and video the page carries are written as files when their own container checks out
- With an output folder, each picture or media file gets the extension of the type its bytes show: `.svg` for SVG, `.avif`, `.bmp`, `.ico` and `.jxl` for those pictures, `.mp4`, `.m4a`, `.mov`, `.webm`, `.ogg`, `.mp3`, `.wav`, `.flac` and `.aac` for audio and video, `.vtt` for captions. Crystalline does not import files with these extensions. So the output names such a file without a link, and a note says why. A `.png`, `.jpg`, `.gif` or `.webp` picture is linked

### MHTML

An MHTML file is read like the page it holds. Its other parts stand in for the files the page points to: pictures come from the archive, and style sheets in the archive count for the hidden check. Nothing is looked up outside the archive. Parts nothing points to are counted.

## How it shows up in the output

The page becomes Markdown with its structure. An `Overview` section comes first: the parts of the page, the size of the main content, headings, lists, tables, links, scripts and more in short lines. Then the main content, then `Outside the main content`. After it: a `Logic` section with one table per form and an `Entities` table with a Mermaid graph of relations, an `Embedded` table with frames, media and the files the page points to, and `Not read` with what Rezzer left out and why.

Example from the W3C forms tutorial:

```markdown
### Form

| Field | Type | Role | Value | Format | Rule | Reads | Flags |
| --- | --- | --- | --- | --- | --- | --- | --- |
| name (Name (required):) | text |  |  |  |  |  | required |
| email (Email:) | text |  |  | email address |  |  |  |
| number (Number:) | text |  | 0 | number from 0 to 100 in steps of 10 |  |  |  |
| license (German License Plate (CCC XXXX 9999):) | text |  |  | pattern `[A-ZÖÄÜ]{1,3} [A-Z]{2,4} [0-9]{1,4}` |  |  |  |
```

## Known limitations

- Scripts are never run. Content that a page builds with JavaScript when it is shown is not there. The output says how many scripts the page has
- Files on disk that the page points to are not read: style sheets and pictures at an address relative to the page (like the folder a browser saves next to the page) or from the root of the site. Their addresses are listed, and the hiding rules in such style sheets are not applied
- Secret values are withheld: password and hidden form fields, fields for secrets and secret `meta` values like a CSRF token. They are listed without the value and without its length
- RDFa is not read, only the Open Graph tags of the page. The output says when a page uses RDFa
- The `srcdoc` page of a frame is not read. Its size is listed
- Safari web archives (`.webarchive`) are not read
- Wikipedia writes its formulas as MathML without TeX. For these Rezzer writes the characters of the formula as code
- On pages that put the title and its dates in a header before the `main` element (like GOV.UK), that header moves after the main content with the rest of the chrome

## How it is tested

The corpus has 13 public HTML pages and one MHTML archive: Wikipedia in English and Korean, MDN, the Python PEPs, the Rust book, GOV.UK, the WHATWG HTML standard, two W3C WAI tutorials, a schema.org example, Standard Ebooks (XHTML) and Aozora Bunko (XHTML in Shift_JIS). See [MANIFEST.md](../../tests/corpus/MANIFEST.md). The output of every page is checked against a stored copy, and each page has a list of facts the output must hold.

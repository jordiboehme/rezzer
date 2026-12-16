// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Text sniffing: decide whether the bytes are text and which text format they hold.
//!
//! Only the first [`SNIFF_BYTES`] are decoded. Order: Markdown frontmatter, the structured
//! formats, G-code and OpenSCAD, Markdown by syntax, then CSV (structured formats often split
//! into equal field counts too), then the tie-breaks: a declared MIME type first, then the
//! extension. A MIME type also raises the confidence of a matching guess and lowers it when
//! it names another table or Markdown format; it never replaces content evidence.

use rezzer_model::{Confidence, FormatId};

use crate::{Found, clean, extension, found};

/// Bytes decoded for sniffing. The reader decodes the whole file later. A caller that detects
/// a prefix of more bytes than this gets the text detection the whole file gets.
pub const SNIFF_BYTES: usize = 1024 * 1024;
/// Lines looked at by the line-based checks.
const HEAD_LINES: usize = 200;
/// Records the extension fallback for CSV and TSV looks at.
const CSV_FALLBACK_RECORDS: usize = 200;

/// Returns None when the bytes are not text. `mime` is a normalized MIME type (no
/// parameters, lowercase).
pub(crate) fn detect(name: &str, mime: Option<&str>, bytes: &[u8]) -> Option<Found> {
    let truncated = bytes.len() > SNIFF_BYTES;
    let sample = sample(bytes);
    let decoded = textenc::decode(sample);
    let text = decoded.text.as_str();

    let (chars, bad) = text.chars().fold((0usize, 0usize), |(n, bad), c| {
        let is_bad = (c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0C' | '\x1B'))
            || c == '\u{FFFD}';
        (n + 1, bad + usize::from(is_bad))
    });
    if chars == 0 || bad * 100 >= chars {
        return None;
    }

    // Cut a partial last line, so a cut-off record does not distort the line checks.
    let text = if truncated {
        text.rfind('\n').map_or(text, |i| &text[..=i])
    } else {
        text
    };
    let enc = decoded.encoding;
    let base = if decoded.confident {
        Confidence::Likely
    } else {
        Confidence::Guess
    };
    let hint = mime.and_then(|m| mime_format(m).map(|f| (f, m)));
    Some(adjust(classify(name, hint, text, enc, base), hint))
}

/// MHTML whose later parts hold raw bytes (`Content-Transfer-Encoding: binary`): such a file
/// fails the text check, but its MIME header block and root part are text. The head of the
/// file is read byte for byte as Latin-1 (every byte one character, so a binary byte never
/// stops the read or shifts a line) up to [`HEAD_LINES`] lines within [`SNIFF_BYTES`], and
/// checked as [`mhtml`] checks text, the mail rule included. Runs before the pattern checks:
/// the MIME header at the start of the file outranks a signature inside a part.
pub(crate) fn mhtml_head(bytes: &[u8]) -> Option<Found> {
    // A header block starts with a field name and its colon; any other file is not decoded.
    // 78 is the line length RFC 5322 2.1.1 asks for, so a field name ends within it.
    let name_end = bytes.iter().take(78).position(|&b| b == b':');
    if !name_end.is_some_and(|n| {
        n > 0
            && bytes[..n]
                .iter()
                .all(|&b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return None;
    }
    let window = &bytes[..bytes.len().min(SNIFF_BYTES)];
    let end = window
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'\n')
        .nth(HEAD_LINES)
        .map_or(window.len(), |(i, _)| i);
    let head: String = window[..end].iter().map(|&b| char::from(b)).collect();
    let lines: Vec<&str> = head.lines().take(HEAD_LINES).collect();
    mhtml(&lines)
}

/// The text format a MIME type names, if it names one Rezzer sniffs for. `text/plain` names
/// none: it is the default of data: URIs and says nothing about the content.
fn mime_format(mime: &str) -> Option<FormatId> {
    match mime {
        "text/csv" | "application/csv" => Some(FormatId::Csv),
        "text/tab-separated-values" => Some(FormatId::Tsv),
        "text/markdown" | "text/x-markdown" => Some(FormatId::Markdown),
        _ => None,
    }
}

/// A MIME type that agrees with a guessed table or Markdown format raises it to likely; one
/// that names another of these formats lowers a likely result to a guess. The format itself
/// never changes.
fn adjust(found: Found, hint: Option<(FormatId, &str)>) -> Found {
    let (format, mut detection) = found;
    let hinted = [FormatId::Csv, FormatId::Tsv, FormatId::Markdown];
    if let Some((hint, mime)) = hint
        && hinted.contains(&format)
    {
        if hint == format && detection.confidence == Confidence::Guess {
            detection.confidence = Confidence::Likely;
            detection
                .evidence
                .push_str(&format!("; MIME type {mime} agrees"));
        } else if hint != format && detection.confidence == Confidence::Likely {
            detection.confidence = Confidence::Guess;
            detection
                .evidence
                .push_str(&format!("; MIME type {mime} disagrees"));
        }
    }
    (format, detection)
}

/// Takes the first [`SNIFF_BYTES`] and trims a character cut in half at the end.
fn sample(bytes: &[u8]) -> &[u8] {
    if bytes.len() <= SNIFF_BYTES {
        return bytes;
    }
    let cut = &bytes[..SNIFF_BYTES];
    let utf16 = cut.starts_with(&[0xFF, 0xFE]) || cut.starts_with(&[0xFE, 0xFF]);
    if utf16 {
        return &cut[..cut.len() & !1];
    }
    match std::str::from_utf8(cut) {
        Err(e) if e.error_len().is_none() => &cut[..e.valid_up_to()],
        _ => cut,
    }
}

fn classify(
    name: &str,
    hint: Option<(FormatId, &str)>,
    text: &str,
    enc: &str,
    base: Confidence,
) -> Found {
    let body = text.trim_start_matches('\u{FEFF}');
    let trimmed = body.trim_start();
    let lines: Vec<&str> = body.lines().take(HEAD_LINES).collect();

    if let Some(f) = markdown_frontmatter(&lines) {
        return f;
    }
    if let Some(f) = reference_definition_first(name, &lines) {
        return f;
    }
    if let Some(f) = gltf(trimmed) {
        return f;
    }
    if json_like(trimmed) {
        return found(
            FormatId::Text,
            base,
            format!("text ({enc}), json-like structure (no JSON reader, kept as text)"),
        );
    }
    if let Some(f) = html(trimmed, &lines) {
        return f;
    }
    if let Some(f) = mhtml(&lines) {
        return f;
    }
    if let Some(f) = emlx(body) {
        return f;
    }
    if let Some(f) = eml(body) {
        return f;
    }
    if let Some(f) = mbox(&lines) {
        return f;
    }
    if trimmed.starts_with("(kicad_sch") {
        return found(
            FormatId::KicadSch,
            Confidence::Certain,
            "s-expression (kicad_sch",
        );
    }
    if trimmed.starts_with("(kicad_pcb") {
        return found(
            FormatId::KicadPcb,
            Confidence::Certain,
            "s-expression (kicad_pcb",
        );
    }
    if let Some(f) = gerber(&lines) {
        return f;
    }
    if let Some(f) = excellon(&lines) {
        return f;
    }
    if let Some(f) = obj(&lines) {
        return f;
    }
    if let Some(f) = gcode(body) {
        return f;
    }
    if let Some(f) = openscad(body) {
        return f;
    }
    if let Some(f) = markdown_syntax(name, &lines) {
        return f;
    }
    if let Some(d) = csvsniff::sniff(body) {
        let (format, label) = if d.delimiter == b'\t' {
            (FormatId::Tsv, "tab".to_string())
        } else {
            (FormatId::Csv, format!("'{}'", d.delimiter as char))
        };
        return found(
            format,
            base,
            format!(
                "delimited text ({enc}), delimiter {label}, {:.0}% of rows with the same field count",
                f64::from(d.consistent_rows) * 100.0
            ),
        );
    }
    if let Some(f) = hint.and_then(|(format, mime)| csv_by_mime(format, mime, body)) {
        return f;
    }
    if let Some(f) = csv_by_extension(name, body) {
        return f;
    }
    // Markdown is a superset of plain text: with nothing else found, the MIME type and then
    // the extension decide.
    if enc == "UTF-8"
        && let Some((FormatId::Markdown, mime)) = hint
    {
        return found(
            FormatId::Markdown,
            Confidence::Likely,
            format!("text ({enc}) with MIME type {mime}, no other format found"),
        );
    }
    if enc == "UTF-8"
        && let Some(ext) = extension(name).filter(|e| e == "md" || e == "markdown")
    {
        return found(
            FormatId::Markdown,
            Confidence::Guess,
            format!("text ({enc}) with extension .{ext}, no other format found"),
        );
    }
    found(FormatId::Text, base, format!("text ({enc})"))
}

/// glTF JSON: a top-level `"asset"` object holding a `"version"` string. A small scanner
/// instead of a JSON parser, because the sample may be cut and files carry large buffers.
fn gltf(t: &str) -> Option<Found> {
    if !t.starts_with('{') {
        return None;
    }
    let b = t.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    // Inside the top-level "asset" object (depth 2).
    let mut in_asset = false;
    // The last string seen, as (depth, start, end); it is a key when a colon follows.
    let mut pending_key: Option<(usize, usize, usize)> = None;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i + 1;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let end = i.min(b.len());
                pending_key = Some((depth, start, end));
            }
            b':' => {
                if let Some((d, s, e)) = pending_key.take() {
                    let key = &b[s..e];
                    let value = t[i + 1..].trim_start();
                    if d == 1 && key == b"asset" && value.starts_with('{') {
                        in_asset = true;
                    } else if d == 2 && in_asset && key == b"version" && value.starts_with('"') {
                        let v: String = value[1..]
                            .chars()
                            .take_while(|&c| c != '"')
                            .take(20)
                            .collect();
                        return Some(found(
                            FormatId::Gltf,
                            Confidence::Likely,
                            format!("json with top-level asset.version {}", crate::clean(&v)),
                        ));
                    }
                }
            }
            b'{' | b'[' => {
                depth += 1;
                pending_key = None;
            }
            b'}' | b']' => {
                if depth == 2 {
                    in_asset = false;
                }
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return None;
                }
                pending_key = None;
            }
            b',' => pending_key = None,
            _ => {}
        }
        i += 1;
    }
    None
}

fn json_like(t: &str) -> bool {
    let mut chars = t.chars();
    match chars.next() {
        Some('{') => matches!(chars.find(|c| !c.is_whitespace()), Some('"' | '}')),
        Some('[') => matches!(
            chars.find(|c| !c.is_whitespace()),
            Some('{' | '[' | '"' | ']' | '-' | '0'..='9' | 't' | 'f' | 'n')
        ),
        _ => false,
    }
}

/// How far the prolog walk reads. A licence comment before the doctype is rarely over a few
/// KiB; the sniff sample is 1 MiB, so the walk stays far below it.
pub(crate) const PROLOG_BYTES: usize = 64 * 1024;

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// What the prolog walk found: the result (None means "not HTML by this rule") and the work
/// it did (bytes consumed plus tokens), which a test bounds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Prolog {
    pub verdict: Option<(Confidence, &'static str)>,
    pub work: usize,
    /// With no verdict: the first element is an HTML head element (`meta`, `title`, `base`,
    /// `link`) or a `div`, with no prefix. Such a file is HTML when its text has HTML
    /// structure ([`html_structure`]).
    pub head_or_div: bool,
}

fn html(t: &str, lines: &[&str]) -> Option<Found> {
    let p = prolog_walk(t);
    if let Some((confidence, evidence)) = p.verdict {
        return Some(found(FormatId::Html, confidence, evidence));
    }
    (p.head_or_div && html_structure(t, lines)).then(|| {
        found(
            FormatId::Html,
            Confidence::Likely,
            "html element first, html structure",
        )
    })
}

/// The HTML elements whose end tag counts as HTML structure: the common ones of body text
/// and the head. A name outside the list is no evidence (prose may write `</x>`).
const END_TAGS: [&str; 44] = [
    "a",
    "article",
    "b",
    "blockquote",
    "body",
    "button",
    "center",
    "code",
    "div",
    "em",
    "font",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "html",
    "i",
    "label",
    "li",
    "main",
    "nav",
    "ol",
    "option",
    "p",
    "pre",
    "script",
    "section",
    "select",
    "small",
    "span",
    "strong",
    "style",
    "table",
    "td",
    "textarea",
    "th",
    "title",
    "tr",
];

/// Whether a text that starts with a head element or a `div` has HTML structure: an end tag of
/// a known element ([`END_TAGS`]) in its first [`PROLOG_BYTES`], at least two of every three
/// of its non-blank lines start with a tag, and no line has Markdown structure (an ATX
/// heading, a list marker, a code fence, a quote, a pipe table, a `](` link). A README that
/// opens with centred HTML and goes on in Markdown, and prose that names a tag, are no HTML.
///
/// Reason for two of three: a page or a mail body saved as HTML puts its tags at the start of
/// most lines (or is one line), while prose that names a tag starts most lines with words.
/// Two of three leaves room for text lines between tags in a hand-written fragment.
fn html_structure(t: &str, lines: &[&str]) -> bool {
    let mut end = t.len().min(PROLOG_BYTES);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    let s = &t[..end];
    // Each `</` reads at most 11 bytes after it (the longest name, `blockquote`, and the
    // byte that ends it), so the scan is linear in the 64 KiB.
    let end_tag = s.match_indices("</").any(|(i, _)| {
        let rest = s.as_bytes()[i + 2..].iter().take(11);
        let name: Vec<u8> = rest
            .take_while(|b| b.is_ascii_alphanumeric())
            .copied()
            .collect();
        let ends = s
            .as_bytes()
            .get(i + 2 + name.len())
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'>');
        ends && END_TAGS
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n.as_bytes()))
    });
    if !end_tag {
        return false;
    }
    let (mut shown, mut tags) = (0usize, 0usize);
    // The element whose raw lines are being skipped: the text inside `style`, `script` and
    // `pre` is CSS, code or preformatted text, not the page's own lines (a CSS comment's
    // ` * ` is no Markdown list).
    let mut inside: Option<&str> = None;
    for l in lines {
        let t = l.trim_start();
        if let Some(name) = inside {
            if close_of(&t.to_ascii_lowercase(), name) {
                inside = None;
            }
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let atx = {
            let level = t.bytes().take_while(|&b| b == b'#').count();
            (1..=6).contains(&level) && t[level..].starts_with(' ')
        };
        let markdown = atx
            || t.starts_with("- ")
            || t.starts_with("* ")
            || t.starts_with("+ ")
            || t.starts_with("> ")
            || t.starts_with("```")
            || t.starts_with("~~~")
            || ordered_item(t)
            || t.contains("](");
        if markdown {
            return false;
        }
        shown += 1;
        tags += usize::from(t.starts_with('<'));
        let lower = t.to_ascii_lowercase();
        inside = RAW_BLOCKS.into_iter().find(|name| {
            lower.match_indices('<').any(|(i, _)| {
                let rest = &lower[i + 1..];
                rest.strip_prefix(name)
                    .is_some_and(|r| r.starts_with(['>', ' ', '\t']) || r.is_empty())
                    && !close_of(&lower[i..], name)
            })
        });
    }
    !pipe_table(lines) && tags * 3 >= shown * 2
}

/// The elements whose lines [`html_structure`] skips up to their end tag.
const RAW_BLOCKS: [&str; 3] = ["style", "script", "pre"];

/// Whether lowercase `line` holds the end tag of `name`.
fn close_of(line: &str, name: &str) -> bool {
    line.match_indices("</").any(|(i, _)| {
        line[i + 2..]
            .strip_prefix(name)
            .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric()))
    })
}

/// Walks the prolog of decoded text (spec 4.2): white space, a BOM, comments, processing
/// instructions (an XML declaration is one) and one DOCTYPE, then the first element. Reads at
/// most [`PROLOG_BYTES`]; every step moves forward, so the work is linear in that cap.
pub(crate) fn prolog_walk(t: &str) -> Prolog {
    let mut end = t.len().min(PROLOG_BYTES);
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    let s = &t[..end];
    let mut work = 0usize;
    let mut pos = 0usize;
    let mut seen_doctype = false;
    let mut head_or_div = false;
    let verdict = loop {
        work += 1;
        let rest = s[pos..].trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        work += s.len() - pos - rest.len();
        pos = s.len() - rest.len();
        let Some(after) = rest.strip_prefix('<') else {
            break None;
        };
        // Bytes of `rest` the token takes; None when it never ends inside the cap.
        let consumed = if let Some(c) = after.strip_prefix("!--") {
            // `<!-->` and `<!--->` are empty comments in the HTML tokenizer.
            if c.starts_with('>') {
                Some(5)
            } else if c.starts_with("->") {
                Some(6)
            } else {
                c.find("-->").map(|i| 4 + i + 3)
            }
        } else if let Some(c) = after.strip_prefix('?') {
            c.find("?>").map(|i| 2 + i + 2)
        } else if let Some(c) = after.strip_prefix('!') {
            if seen_doctype || !starts_with_ci(c, "doctype") {
                break None;
            }
            seen_doctype = true;
            let decl = &c[7..];
            let Some(n) = doctype_end(decl) else {
                work += decl.len();
                break None;
            };
            if let Some(evidence) = doctype_verdict(&decl[..n]) {
                work += n;
                break Some((Confidence::Certain, evidence));
            }
            Some(1 + 1 + 7 + n + 1)
        } else {
            work += 1;
            let verdict = element_verdict(after, &mut work);
            head_or_div = verdict.is_none() && head_or_div_first(after);
            break verdict;
        };
        let Some(n) = consumed else {
            break None;
        };
        work += n;
        pos += n;
    };
    Prolog {
        verdict,
        work,
        head_or_div,
    }
}

/// True when the element that `after` (the text after its `<`) opens is an HTML head element
/// (`meta`, `title`, `base`, `link`) or a `div`, with no prefix.
fn head_or_div_first(after: &str) -> bool {
    let name_end = after
        .find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
        .unwrap_or(after.len());
    let name = &after[..name_end];
    ["meta", "title", "base", "link", "div"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Offset of the `>` that ends a DOCTYPE declaration (text after `<!DOCTYPE`), skipping
/// quoted ids and an internal subset in brackets. None when it never ends.
fn doctype_end(s: &str) -> Option<usize> {
    let (mut quote, mut depth) = (None, 0usize);
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) => {
                if b == q {
                    quote = None;
                }
            }
            (None, b'"' | b'\'') => quote = Some(b),
            (None, b'[') => depth += 1,
            (None, b']') => depth = depth.saturating_sub(1),
            (None, b'>') if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// The evidence when the DOCTYPE names `html`: "xhtml doctype" when an id names XHTML.
fn doctype_verdict(decl: &str) -> Option<&'static str> {
    let decl = decl.trim_start();
    let name_end = decl
        .find(|c: char| c.is_whitespace() || c == '[')
        .unwrap_or(decl.len());
    if !decl[..name_end].eq_ignore_ascii_case("html") {
        return None;
    }
    // Only the quoted public and system identifiers count, not an internal subset.
    let mut ids = String::new();
    let (mut quote, mut start) = (None, 0);
    for (i, b) in decl.bytes().enumerate() {
        match (quote, b) {
            (Some(q), _) if b == q => {
                ids.push_str(&decl[start..i]);
                ids.push(' ');
                quote = None;
            }
            (Some(_), _) => {}
            (None, b'"' | b'\'') => (quote, start) = (Some(b), i + 1),
            (None, b'[') => break,
            _ => {}
        }
    }
    Some(if ids.to_ascii_lowercase().contains("xhtml") {
        "xhtml doctype"
    } else {
        "html doctype"
    })
}

/// The first element decides: `html` (with an XHTML prefix if it has one) is certain,
/// `head` or `body` first is likely, any other element is not HTML. `after` follows the `<`.
fn element_verdict(after: &str, work: &mut usize) -> Option<(Confidence, &'static str)> {
    let name_end = after
        .find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
        .unwrap_or(after.len());
    *work += name_end;
    let name = &after[..name_end];
    let (prefix, local) = match name.rsplit_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, name),
    };
    if local.eq_ignore_ascii_case("html") {
        let ok = prefix.is_none_or(|p| declares_xhtml(&after[name_end..], p, work));
        return ok.then_some((Confidence::Certain, "html root element"));
    }
    if prefix.is_none()
        && (local.eq_ignore_ascii_case("head") || local.eq_ignore_ascii_case("body"))
    {
        return Some((Confidence::Likely, "html document without html element"));
    }
    None
}

/// True when the start tag (text after the element name) holds `xmlns:prefix="<XHTML>"`.
fn declares_xhtml(tag: &str, prefix: &str, work: &mut usize) -> bool {
    let Some(len) = doctype_end(tag) else {
        *work += tag.len();
        return false;
    };
    *work += len;
    let tag = &tag[..len];
    let key = format!("xmlns:{prefix}");
    let mut from = 0;
    while let Some(i) = tag[from..].find(&key) {
        let after = tag[from + i + key.len()..].trim_start();
        if let Some(v) = after.strip_prefix('=') {
            let v = v.trim_start();
            if let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) {
                let val = &v[1..];
                if val.find(q).is_some_and(|e| &val[..e] == XHTML_NS) {
                    return true;
                }
            }
        }
        from += i + key.len();
    }
    false
}

/// `Name:` with a printable ASCII name and no space before the colon (RFC 5322 field).
fn header_name(line: &str) -> Option<&str> {
    let colon = line.find(':')?;
    let name = &line[..colon];
    (!name.is_empty()
        && name
            .bytes()
            .all(|b| (b'!'..=b'~').contains(&b) && b != b':'))
    .then_some(name)
}

/// Header names in the block starting at `lines[0]`, or None when a line is no header.
/// The whole block is read: provider mail often has dozens of `Received` and `ARC-*` lines
/// before `From`.
fn header_block<'a>(lines: &[&'a str]) -> Option<Vec<&'a str>> {
    let mut names = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            if names.is_empty() {
                return None;
            }
            continue;
        }
        names.push(header_name(line)?);
    }
    Some(names)
}

/// The header fields of the block starting at `lines[0]`, folded lines joined to their
/// field, and the number of lines the block takes. None when a line is no header or the
/// block is empty.
fn header_fields(lines: &[&str]) -> Option<(Vec<(String, String)>, usize)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut used = 0;
    for line in lines {
        used += 1;
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            let (_, value) = fields.last_mut()?;
            value.push(' ');
            value.push_str(line.trim());
            continue;
        }
        let name = header_name(line)?;
        fields.push((name.to_string(), line[name.len() + 1..].trim().to_string()));
    }
    (!fields.is_empty()).then_some((fields, used))
}

fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The value of a parameter of a MIME header value (`type="text/html"`), quotes taken
/// off. The name is matched without regard to case.
fn mime_param<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    value.split(';').skip(1).find_map(|p| {
        let (key, val) = p.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| val.trim().trim_matches('"'))
    })
}

fn is_html_type(media: &str) -> bool {
    let media = media.split(';').next().unwrap_or("").trim();
    media.eq_ignore_ascii_case("text/html") || media.eq_ignore_ascii_case("application/xhtml+xml")
}

/// MHTML, a web page saved as one file (RFC 2557): a MIME header block whose Content-Type
/// is multipart/related with an HTML root. The `type` parameter names the root's type;
/// without it the first part is the root (RFC 2387). Browsers write From, Subject and Date
/// too, so this runs before the mail check. A mail with an HTML body and its pictures has
/// the same shape: a block with a mail header (To, Cc, Bcc, Reply-To, In-Reply-To,
/// References, Message-ID, Received, Return-Path, Delivered-To, DKIM-Signature, Sender)
/// stays a mail, unless Chrome's `Snapshot-Content-Location` marks it as a saved page
/// (then the result is certain).
fn mhtml(lines: &[&str]) -> Option<Found> {
    let (fields, used) = header_fields(lines)?;
    let content_type = field(&fields, "Content-Type")?;
    let media = content_type.split(';').next().unwrap_or("").trim();
    if !media.eq_ignore_ascii_case("multipart/related") {
        return None;
    }
    let snapshot = field(&fields, "Snapshot-Content-Location").is_some();
    let mail = [
        "To",
        "Cc",
        "Bcc",
        "Reply-To",
        "In-Reply-To",
        "References",
        "Message-ID",
        "Received",
        "Return-Path",
        "Delivered-To",
        "DKIM-Signature",
        "Sender",
    ]
    .into_iter()
    .any(|n| field(&fields, n).is_some());
    if mail && !snapshot {
        return None;
    }
    let root = match mime_param(content_type, "type") {
        Some(t) => {
            if !is_html_type(t) {
                return None;
            }
            "the type parameter"
        }
        None => {
            let boundary = mime_param(content_type, "boundary").filter(|b| !b.is_empty())?;
            let delimiter = format!("--{boundary}");
            let rest = &lines[used.min(lines.len())..];
            let start = rest.iter().position(|l| l.trim_end() == delimiter)?;
            let (part, _) = header_fields(&rest[start + 1..])?;
            if !field(&part, "Content-Type").is_some_and(is_html_type) {
                return None;
            }
            "the first part"
        }
    };
    // Only a browser writes this header: the file is a saved page.
    let (confidence, saved) = if snapshot {
        (Confidence::Certain, ", Snapshot-Content-Location")
    } else {
        (Confidence::Likely, "")
    };
    Some(found(
        FormatId::Mhtml,
        confidence,
        format!("MIME header block, multipart/related with an HTML root (by {root}){saved}"),
    ))
}

/// The most digits an Apple Mail count line may have. 12 digits count up to about 1 TB, far
/// past any per-unit limit, while a longer digit run is more likely a number in prose or data
/// than an Apple Mail count line.
const EMLX_COUNT_DIGITS: usize = 12;

/// Apple Mail's `.emlx`: a line with the message's byte count (Apple Mail pads it with
/// spaces), then the message. The lines after the count line must pass the mail rule of
/// [`eml`] itself, so a text or CSV file that starts with a number line stays what it is.
fn emlx(text: &str) -> Option<Found> {
    let (first, rest) = text.split_once('\n')?;
    let count = first.trim_end_matches('\r').trim_matches(' ');
    if count.is_empty()
        || count.len() > EMLX_COUNT_DIGITS
        || !count.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    eml(rest)?;
    Some(found(
        FormatId::Emlx,
        Confidence::Likely,
        "byte count line followed by a mail header block",
    ))
}

/// The most bytes of a header block the mail rule looks at: the header cap of the mail reader
/// (`mimeparts::Caps::default().max_header_bytes`, 256 KiB). The reader parses no field past
/// it, so a field there is no evidence the read can show; a block still going at this bound
/// is judged on the fields before it ([`eml`]). The block is scanned by bytes, not lines: one
/// field folded over thousands of lines (100,000 addresses in To) must not hide the Subject
/// and Date after it.
pub const MAIL_HEAD_BYTES: usize = 256 * 1024;

/// The header names of the block at the start of `text`, looked at up to `bound` bytes, and
/// whether the block is still going at the bound. None when a line is no field or fold, or a
/// fold comes first.
fn mail_head(text: &str, bound: usize) -> Option<(Vec<&str>, bool)> {
    let mut names = Vec::new();
    let mut seen = 0;
    for line in text.split('\n') {
        if seen >= bound {
            return Some((names, true));
        }
        seen += line.len() + 1;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if line.starts_with([' ', '\t']) {
            if names.is_empty() {
                return None;
            }
            continue;
        }
        names.push(header_name(line)?);
    }
    Some((names, false))
}

fn eml(text: &str) -> Option<Found> {
    eml_within(text, MAIL_HEAD_BYTES)
}

/// A mail header block: From and two more mail fields. A block still going after `bound`
/// bytes needs From and one more: that many bytes of nothing but fields and folds are
/// evidence themselves.
fn eml_within(text: &str, bound: usize) -> Option<Found> {
    let (names, open) = mail_head(text, bound)?;
    let has = |n: &str| names.iter().any(|h| h.eq_ignore_ascii_case(n));
    if !has("From") {
        return None;
    }
    let others = [
        "Date",
        "Subject",
        "To",
        "Message-ID",
        "MIME-Version",
        "Received",
    ]
    .into_iter()
    .filter(|n| has(n))
    .count();
    if others < if open { 1 } else { 2 } {
        return None;
    }
    let found_names: Vec<&str> = ["From", "Date", "Subject"]
        .into_iter()
        .filter(|n| has(n))
        .collect();
    let still = if open {
        format!(", still going after {bound} bytes")
    } else {
        String::new()
    };
    Some(found(
        FormatId::Eml,
        Confidence::Likely,
        format!("mail header block with {}{still}", found_names.join(", ")),
    ))
}

fn mbox(lines: &[&str]) -> Option<Found> {
    let first = lines.first()?;
    if !first.starts_with("From ") {
        return None;
    }
    let names = header_block(&lines[1..])?;
    if names.is_empty() {
        return None;
    }
    Some(found(
        FormatId::Mbox,
        Confidence::Likely,
        "mbox \"From \" separator line followed by mail headers",
    ))
}

fn gerber(lines: &[&str]) -> Option<Found> {
    let hit = lines
        .iter()
        .take(50)
        .map(|l| l.trim_start())
        .find(|l| l.starts_with("%FS") || l.starts_with("%MO"))?;
    Some(found(
        FormatId::Gerber,
        Confidence::Likely,
        format!("gerber statement {}", &hit[..3]),
    ))
}

/// Excellon drill files: an `M48` header, or a header with units (`METRIC`/`INCH`) and tool
/// definitions (`T<n>C<diameter>`), or a `%` header end with `G05`/`G90`, a `T<n>` tool
/// selection line and bare coordinate lines (Allegro and other writers without `M48`).
fn excellon(lines: &[&str]) -> Option<Found> {
    let head = || lines.iter().take(HEAD_LINES).map(|l| l.trim());
    if head().take(50).any(|l| l == "M48") {
        return Some(found(
            FormatId::Excellon,
            Confidence::Likely,
            "excellon header M48",
        ));
    }
    let units = head().any(|l| l.starts_with("METRIC") || l.starts_with("INCH"));
    let tool_def = head().any(|l| {
        let b = l.as_bytes();
        let digits = b.iter().skip(1).take_while(|c| c.is_ascii_digit()).count();
        b.first() == Some(&b'T') && digits > 0 && l[1 + digits..].contains('C')
    });
    if units && tool_def {
        return Some(found(
            FormatId::Excellon,
            Confidence::Likely,
            "excellon header with units and tool definitions",
        ));
    }
    let percent = head().any(|l| l == "%");
    let mode = head().any(|l| l == "G90" || l == "G05");
    let coords = head()
        .filter(|l| {
            let b = l.as_bytes();
            matches!(b.first(), Some(b'X' | b'Y'))
                && b.get(1).is_some_and(|c| c.is_ascii_digit() || *c == b'-')
        })
        .count();
    let tool_select = head()
        .any(|l| l.len() > 1 && l.starts_with('T') && l[1..].bytes().all(|b| b.is_ascii_digit()));
    if percent && mode && tool_select && coords >= 2 {
        return Some(found(
            FormatId::Excellon,
            Confidence::Likely,
            "excellon program: % header end, G90/G05, tool selection and coordinate lines",
        ));
    }
    None
}

/// Comment lines are skipped: slicers put hundreds of `;` thumbnail lines before the first
/// command. The whole sample is scanned until enough command lines were seen. A leading
/// line number (`N10 G21`) is skipped and the next word decides.
fn gcode(body: &str) -> Option<Found> {
    const ENOUGH: usize = 200;
    let (mut total, mut gm, mut other) = (0usize, 0usize, 0usize);
    for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if matches!(line.as_bytes()[0], b';' | b'(' | b'%') {
            continue;
        }
        total += 1;
        let mut words = line.split_whitespace();
        let mut word = words.next().unwrap_or("");
        let numbered = |w: &str| w.len() > 1 && w.as_bytes()[1].is_ascii_digit();
        let line_number = word.starts_with('N') && numbered(word);
        if line_number {
            // "N10G21" is written without a space too.
            let digits = word[1..].bytes().take_while(u8::is_ascii_digit).count();
            word = if word.len() > 1 + digits {
                &word[1 + digits..]
            } else {
                words.next().unwrap_or("")
            };
        }
        match word.as_bytes().first() {
            Some(b'G' | b'M') if numbered(word) => gm += 1,
            Some(b'T') if numbered(word) => other += 1,
            _ if line_number => other += 1,
            _ => {}
        }
        if total >= ENOUGH {
            break;
        }
    }
    // Tool and line-number words alone prove nothing; at least two G or M words are needed.
    if total < 3 || gm < 2 || (gm + other) * 2 <= total {
        return None;
    }
    Some(found(
        FormatId::Gcode,
        Confidence::Likely,
        format!(
            "{} of {total} command lines are G/M/T codes or numbered blocks",
            gm + other
        ),
    ))
}

/// OpenSCAD: a `module NAME(` or `function NAME(...) =` definition, an `include <x.scad>` or
/// `use <x.scad>` line, or at least two distinct signs among `include <`, `use <`, `$fn`,
/// primitive calls, `translate([`/`rotate([`, `color(` and `text(`. A Python `def ` line or a fenced code block rules it out (source
/// code in another language, or a document that quotes OpenSCAD).
fn openscad(body: &str) -> Option<Found> {
    let mut end = body.len().min(64 * 1024);
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let head = &body[..end];
    let mut signs: Vec<&str> = Vec::new();
    let add = |s: &'static str, signs: &mut Vec<&str>| {
        if !signs.contains(&s) {
            signs.push(s);
        }
    };
    for line in head.lines().map(str::trim_start) {
        if line.starts_with("def ") || line.starts_with("```") || line.starts_with("~~~") {
            return None;
        }
        if let Some(rest) = line.strip_prefix("module ")
            && ident_then_paren(rest)
        {
            return Some(found(
                FormatId::Openscad,
                Confidence::Likely,
                "openscad module definition",
            ));
        }
        for (prefix, sign) in [("include <", "include <"), ("use <", "use <")] {
            if let Some(rest) = line.strip_prefix(prefix) {
                // `include <file.scad>` names an OpenSCAD file: proof on its own (a C
                // include has a `#` in front and another extension).
                if rest
                    .split('>')
                    .next()
                    .is_some_and(|f| f.trim().ends_with(".scad"))
                {
                    return Some(found(
                        FormatId::Openscad,
                        Confidence::Likely,
                        format!("openscad {prefix}...scad>"),
                    ));
                }
                add(sign, &mut signs);
            }
        }
        // `function NAME(args) = expr;` is OpenSCAD's own form (JavaScript and others use
        // a block), so it counts like a module definition.
        if let Some(rest) = line.strip_prefix("function ")
            && ident_then_paren(rest)
            && rest
                .find(')')
                .is_some_and(|i| rest[i + 1..].trim_start().starts_with('='))
        {
            return Some(found(
                FormatId::Openscad,
                Confidence::Likely,
                "openscad function definition",
            ));
        }
    }
    if head.contains("$fn") {
        add("$fn", &mut signs);
    }
    for (call, arg) in calls(head) {
        let sign = match call {
            "cube" => "cube(",
            "sphere" => "sphere(",
            "cylinder" => "cylinder(",
            "polygon" => "polygon(",
            "polyhedron" => "polyhedron(",
            "linear_extrude" => "linear_extrude(",
            "rotate_extrude" => "rotate_extrude(",
            "color" => "color(",
            "text" => "text(",
            "translate" if arg == Some('[') => "translate([",
            "rotate" if arg == Some('[') => "rotate([",
            _ => continue,
        };
        add(sign, &mut signs);
        if signs.len() >= 6 {
            break;
        }
    }
    if signs.len() < 2 {
        return None;
    }
    Some(found(
        FormatId::Openscad,
        Confidence::Likely,
        format!("openscad signs {}", signs.join(", ")),
    ))
}

/// `NAME(` with optional spaces before the parenthesis.
fn ident_then_paren(s: &str) -> bool {
    let n = s
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    n > 0 && s[n..].trim_start().starts_with('(')
}

/// Function calls `name (` in `text` with the first non-space character of the argument.
/// A name right after `.` or another identifier character is a method or part of a longer
/// name and is skipped.
fn calls(text: &str) -> impl Iterator<Item = (&str, Option<char>)> {
    let b = text.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < b.len() {
            let start = i;
            if b[i].is_ascii_alphabetic() || b[i] == b'_' {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                let prev = start.checked_sub(1).map(|p| b[p]);
                let method = matches!(prev, Some(b'.' | b'$'))
                    || prev.is_some_and(|p| p.is_ascii_alphanumeric() || p == b'_');
                let mut j = i;
                while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                    j += 1;
                }
                if !method && b.get(j) == Some(&b'(') {
                    let arg = text[j + 1..].trim_start().chars().next();
                    return Some((&text[start..i], arg));
                }
            } else {
                i += 1;
            }
        }
        None
    })
}

/// A `.md` or `.markdown` file whose first line is a link reference definition (`[foo]: url`).
fn reference_definition_first(name: &str, lines: &[&str]) -> Option<Found> {
    extension(name).filter(|e| e == "md" || e == "markdown")?;
    let first = lines.first()?.trim_start();
    let rest = first.strip_prefix('[')?;
    let (label, after) = rest.split_once("]:")?;
    if label.is_empty() || label.contains(['[', ']']) || after.trim().is_empty() {
        return None;
    }
    Some(found(
        FormatId::Markdown,
        Confidence::Guess,
        "extension .md and a link reference definition on the first line",
    ))
}

fn markdown_frontmatter(lines: &[&str]) -> Option<Found> {
    let kind = frontmatter(lines)?;
    Some(found(
        FormatId::Markdown,
        Confidence::Likely,
        format!("{kind} frontmatter"),
    ))
}

fn markdown_syntax(name: &str, lines: &[&str]) -> Option<Found> {
    let mut kinds = Vec::new();
    let is_hash = |l: &str| l.starts_with('#');
    // The closing frontmatter fence counts as a blank line before a heading, but only when
    // the body has no `key:` lines: there a `#` line is a comment in a later YAML document.
    let fence = frontmatter_end(lines)
        .map(|(end, _)| end)
        .filter(|&end| !lines[end + 1..].iter().any(|l| yaml_key_line(l.trim_end())));
    let heading = lines.iter().enumerate().any(|(i, l)| {
        let level = l.bytes().take_while(|&b| b == b'#').count();
        let atx = (1..=6).contains(&level) && l[level..].starts_with(' ');
        // Shell and Python comments come in runs; a heading stands alone.
        let after_fence = i > 0 && fence == Some(i - 1);
        let alone = (i == 0 || lines[i - 1].trim().is_empty() || after_fence)
            && lines.get(i + 1).is_none_or(|n| !is_hash(n));
        atx && alone
    });
    if heading {
        kinds.push("atx headings");
    }
    if lines.iter().any(|l| {
        // Top-level items only: indented dashes are mostly YAML or code.
        l.starts_with("- ") || l.starts_with("* ") || l.starts_with("+ ") || ordered_item(l)
    }) {
        kinds.push("list markers");
    }
    if lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("```") || t.starts_with("~~~")
    }) {
        kinds.push("fenced code");
    }
    // A pipe table (header row, delimiter row) is a strong signal: with a heading, a list or
    // prose it is Markdown, not `|` separated data, and so is a lone table in a .md file.
    if pipe_table(lines) {
        let prose = lines.iter().any(|l| prose_line(l));
        let md_ext = extension(name).is_some_and(|e| e == "md" || e == "markdown");
        if !kinds.is_empty() || prose || md_ext {
            kinds.push("pipe table");
        }
        if kinds.len() == 1 && prose {
            kinds.push("prose");
        }
        if kinds.len() == 1 && md_ext {
            kinds.push("extension");
        }
    }
    if kinds.len() < 2 {
        return None;
    }
    Some(found(
        FormatId::Markdown,
        Confidence::Likely,
        format!("markdown syntax: {}", kinds.join(", ")),
    ))
}

/// A pipe table: a line with `|`, then a delimiter row such as `| --- | :---: |`.
fn pipe_table(lines: &[&str]) -> bool {
    lines
        .windows(2)
        .any(|w| w[0].contains('|') && delimiter_row(w[1]))
}

fn delimiter_row(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('|') || !t.contains('-') {
        return false;
    }
    let cells: Vec<&str> = t.trim_matches('|').split('|').collect();
    cells.iter().all(|c| {
        let c = c.trim().trim_start_matches(':').trim_end_matches(':');
        !c.is_empty() && c.bytes().all(|b| b == b'-')
    })
}

/// A line of prose: at least four words, no `|`, not a heading, list item or code fence.
fn prose_line(line: &str) -> bool {
    let t = line.trim();
    !t.contains('|')
        && !t.starts_with(['#', '-', '*', '+', '`', '~', '>'])
        && t.split_whitespace().count() >= 4
}

fn ordered_item(t: &str) -> bool {
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    (1..=9).contains(&digits) && t[digits..].starts_with(". ")
}

/// YAML (`---`) or TOML (`+++`) frontmatter: a fence on line 1, a mapping (`key: value` or
/// `key = value` lines), a closing fence and a body. A body made only of YAML lines (keys,
/// list items, indented lines, comments, document fences) is a multi-document YAML file,
/// not Markdown; one prose line in the body is enough for Markdown. A `#` line is both a
/// YAML comment and a Markdown heading: in a body without `key:` lines it is a heading.
fn frontmatter(lines: &[&str]) -> Option<&'static str> {
    let (i, kind) = frontmatter_end(lines)?;
    let body: Vec<&str> = lines[i + 1..]
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .collect();
    let keys = body.iter().any(|l| yaml_key_line(l));
    let yaml_only = body.iter().all(|l| {
        l.starts_with([' ', '\t'])
            || l.starts_with("- ")
            || *l == "-"
            || (l.starts_with('#') && (keys || !atx_heading(l)))
            || *l == "---"
            || *l == "..."
            || yaml_key_line(l)
    });
    (!body.is_empty() && !yaml_only).then_some(kind)
}

/// `#` to `######`, a space and text.
fn atx_heading(l: &str) -> bool {
    let level = l.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&level) && l[level..].starts_with(' ') && !l[level..].trim().is_empty()
}

/// The line index of the closing fence of frontmatter that opens on line 1, and its kind.
fn frontmatter_end(lines: &[&str]) -> Option<(usize, &'static str)> {
    let first = lines.first()?.trim_end();
    let (fence, close_alt, kind, sep) = match first {
        "---" => ("---", "...", "yaml", ':'),
        "+++" => ("+++", "+++", "toml", '='),
        _ => return None,
    };
    let mut keys = 0;
    for (i, line) in lines.iter().enumerate().skip(1) {
        let l = line.trim_end();
        if l == fence || l == close_alt {
            return (keys > 0).then_some((i, kind));
        }
        let t = l.trim_start();
        if t.is_empty() || t.starts_with('#') || l.starts_with([' ', '\t']) || t.starts_with("- ") {
            continue;
        }
        let key = t.split(sep).next().unwrap_or("");
        if t.contains(sep) && !key.trim().is_empty() && !key.trim().contains(' ') {
            keys += 1;
        } else if sep == '=' && t.starts_with('[') {
            continue;
        } else {
            return None;
        }
    }
    None
}

/// `key:` followed by a space or the line end, with a key of word characters.
fn yaml_key_line(l: &str) -> bool {
    let n = l
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        .count();
    n > 0 && (l[n..].starts_with(": ") || &l[n..] == ":")
}

/// Wavefront OBJ: most non-comment lines start with an OBJ keyword, and at least one vertex
/// line has three numbers.
fn obj(lines: &[&str]) -> Option<Found> {
    const KEYWORDS: &[&str] = &[
        "v", "vt", "vn", "vp", "f", "l", "p", "g", "o", "s", "usemtl", "mtllib",
    ];
    let (mut total, mut hits, mut vertex) = (0usize, 0usize, false);
    for line in lines.iter().map(|l| l.trim()) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        total += 1;
        let mut words = line.split_whitespace();
        let key = words.next().unwrap_or("");
        if KEYWORDS.contains(&key) {
            hits += 1;
        }
        if key == "v" && words.take(3).filter(|w| w.parse::<f64>().is_ok()).count() == 3 {
            vertex = true;
        }
    }
    if total < 3 || !vertex || hits * 2 <= total {
        return None;
    }
    Some(found(
        FormatId::Obj,
        Confidence::Likely,
        format!("wavefront obj: {hits} of {total} lines start with obj keywords"),
    ))
}

/// The MIME fallback: `text/csv` or `text/tab-separated-values` and every one of the first
/// records has the same field count of at least two. Likely: the sender declared the format.
fn csv_by_mime(format: FormatId, mime: &str, body: &str) -> Option<Found> {
    let delimiter = match format {
        FormatId::Csv => b',',
        FormatId::Tsv => b'\t',
        _ => return None,
    };
    let width = uniform_width(body, delimiter)?;
    Some(found(
        format,
        Confidence::Likely,
        format!("MIME type {mime} and {width} fields in every record; content sniffing declined"),
    ))
}

/// The extension fallback: `.csv` or `.tsv` and every one of the first records has the same
/// field count of at least two.
fn csv_by_extension(name: &str, body: &str) -> Option<Found> {
    let ext = extension(name)?;
    let (format, delimiter) = match ext.as_str() {
        "csv" => (FormatId::Csv, b','),
        "tsv" => (FormatId::Tsv, b'\t'),
        _ => return None,
    };
    let Some(width) = uniform_width(body, delimiter) else {
        return small_ragged(&ext, format, body, delimiter);
    };
    Some(found(
        format,
        Confidence::Guess,
        format!(
            "extension .{} and {width} fields in every record; content sniffing declined",
            clean(&ext)
        ),
    ))
}

/// The ragged rule for a small file with a `.csv` or `.tsv` extension: 3 to 9 lines, the header
/// and the first record agree on a field count of at least two, later records do not.
fn small_ragged(ext: &str, format: FormatId, body: &str, delimiter: u8) -> Option<Found> {
    let lines = body.lines().filter(|l| !l.trim().is_empty()).count();
    if !(3..=9).contains(&lines) {
        return None;
    }
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(body.as_bytes());
    let records: Vec<csv::StringRecord> = rdr.records().take(2).filter_map(|r| r.ok()).collect();
    // A header names columns: short cells, no sentence ends (prose also splits at commas).
    let header_like = records.first().is_some_and(|r| {
        r.iter()
            .all(|c| c.chars().count() <= 40 && !c.trim_end().ends_with(['.', '?', '!']))
    });
    let widths: Vec<usize> = records.iter().map(|r| r.len()).collect();
    if !header_like {
        return None;
    }
    match widths.as_slice() {
        [a, b] if a == b && *a >= 2 => Some(found(
            format,
            Confidence::Guess,
            format!(
                "extension .{} and {a} fields in the first records, later records ragged; content sniffing declined",
                clean(ext)
            ),
        )),
        _ => None,
    }
}

/// The field count shared by every one of the first records, if it is at least two.
fn uniform_width(body: &str, delimiter: u8) -> Option<usize> {
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(body.as_bytes());
    let mut width = None;
    for rec in rdr.records().take(CSV_FALLBACK_RECORDS) {
        let n = rec.ok()?.len();
        match width {
            None if n >= 2 => width = Some(n),
            Some(w) if w == n => {}
            _ => return None,
        }
    }
    width
}

#[cfg(test)]
mod prolog_tests {
    use super::*;

    #[test]
    fn work_is_bounded_by_the_cap_for_hostile_prologs() {
        let hostile = [
            "<!--".repeat(100_000),
            "<?".repeat(100_000),
            format!("<!DOCTYPE {}", "[\"'".repeat(100_000)),
            "<!---->".repeat(50_000),
            " ".repeat(300_000) + "<html>",
            format!("<h:html {}", "xmlns:h=\"".repeat(50_000)),
            format!("\u{FEFF}{}", "\u{0}".repeat(300_000)),
        ];
        for h in &hostile {
            let p = prolog_walk(h);
            assert!(p.work <= 3 * PROLOG_BYTES, "work {} for {:.20}", p.work, h);
        }
    }

    #[test]
    fn work_counts_the_scan_of_an_element_tag() {
        let tag = format!("<h:html {}", "a=\"b\" ".repeat(1000));
        let p = prolog_walk(&tag);
        assert!(
            p.work >= tag.len(),
            "work {} for {} bytes",
            p.work,
            tag.len()
        );
    }

    #[test]
    fn empty_comments_and_internal_subset_xhtml() {
        let v = |t: &str| prolog_walk(t).verdict;
        let html = Some((Confidence::Certain, "html root element"));
        assert_eq!(v("<!--><html>"), html);
        assert_eq!(v("<!---><html>"), html);
        assert_eq!(
            v("<!DOCTYPE html [ <!ENTITY x \"xhtml\"> ]>"),
            Some((Confidence::Certain, "html doctype"))
        );
        assert_eq!(
            v("<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0//EN\" \"x.dtd\">"),
            Some((Confidence::Certain, "xhtml doctype"))
        );
    }

    #[test]
    fn work_does_not_grow_with_input_beyond_the_cap() {
        let small = prolog_walk(&"<!--x-->".repeat(PROLOG_BYTES));
        let large = prolog_walk(&"<!--x-->".repeat(PROLOG_BYTES * 8));
        assert_eq!(small, large);
    }

    #[test]
    fn work_is_linear_below_the_cap() {
        let a = prolog_walk(&format!("{}<html>", "<!--x-->".repeat(1000)));
        let b = prolog_walk(&format!("{}<html>", "<!--x-->".repeat(2000)));
        assert!(b.work <= 2 * a.work + 8, "{} vs {}", a.work, b.work);
        assert_eq!(a.verdict, Some((Confidence::Certain, "html root element")));
    }
}

#[cfg(test)]
mod mail_tests {
    use super::*;

    #[test]
    fn the_mail_bound_moves_both_ways_with_a_small_value() {
        let mail = "From: a@example.org\r\nX-Pad: 0123456789\r\nSubject: s\r\nDate: d\r\n\r\nb\r\n";
        let subject = mail.find("Subject").unwrap();
        // Subject and Date within the bound: a closed block with From and two more fields.
        let f = eml_within(mail, mail.len()).unwrap();
        assert_eq!(f.1.evidence, "mail header block with From, Date, Subject");
        // The bound before Subject: the block is still going with From alone, no mail.
        assert!(eml_within(mail, subject).is_none());
        // From and To before the bound of an open block: a mail.
        let to = "From: a@example.org\r\nTo: b@example.net\r\nX-Pad: 0123456789\r\n\r\nb\r\n";
        let f = eml_within(to, to.find("X-Pad").unwrap()).unwrap();
        assert_eq!(f.0, FormatId::Eml);
        // The same block closed within the bound has only one field more: no mail.
        assert!(eml_within(to, to.len()).is_none());
    }
}

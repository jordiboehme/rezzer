// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! HTML in a Markdown file, read through the HTML reader (spec 23, the `html` feature).
//!
//! - An HTML block that closes every element it opens is read with
//!   [`rezzer_html::read_fragment`]; its blocks, pictures, listed entries and losses take the
//!   place of the code block. An HTML block that does not (the `<details>` / Markdown /
//!   `</details>` pattern, where blank lines split the HTML) stays a code block.
//! - A block of HTML comments only is left out; one Info loss counts these blocks.
//! - A balanced block that gives nothing (HTML never shows a `style`, a `title` or a `meta` in
//!   a body) stays a code block too, so its text is still there to read.
//! - Comments inside a block that is read are left out with no count, as on a page (spec
//!   13.7): only whole comment blocks, which were code before, are counted.
//! - Inline HTML: a `<br>` is a line break and one whole `<img ...>` tag a picture, listed and
//!   linked as a Markdown image is. Every other
//!   inline tag stays literal text, because the parser gives a tag, its text and its end tag as
//!   separate events.
//!
//! One [`BodyState`] serves the whole file, so heading slugs, picture numbers, anchors and
//! footnote labels stay unique across the HTML blocks and the Markdown around them: the
//! Markdown headings take their slugs from the same state, and every footnote label the
//! Markdown text names is taken before the first block is read.

use rezzer_html::{BodyState, FragmentInput, read_fragment};
use rezzer_model::{Asset, Blob, Block, Document, Embedded, FormField, Graph, Inline, Loss};

use super::Builder;

/// What the HTML blocks of one file gave besides their blocks.
#[derive(Default)]
pub(super) struct Html {
    state: BodyState,
    caps: htmlparts::Caps,
    extract_assets: bool,
    /// Blocks of HTML comments only, left out.
    comment_blocks: u64,
    assets: Vec<Asset>,
    pub(super) blobs: Vec<Blob>,
    embedded: Vec<Embedded>,
    fields: Vec<FormField>,
    graphs: Vec<Graph>,
    /// The last offset whose line is known, and that line: lines are counted on from there.
    line_at: (usize, usize),
}

impl Html {
    pub(super) fn new(extract_assets: bool) -> Self {
        Html {
            extract_assets,
            line_at: (0, 1),
            ..Html::default()
        }
    }

    /// Takes every footnote label the Markdown text may name (`[^label]`, in a reference or a
    /// definition), case folded, so no HTML note takes one. A label that is no footnote (in
    /// code, say) is taken too, which costs nothing but a free name.
    pub(super) fn take_markdown_labels(&mut self, text: &str) {
        let mut rest = text;
        while let Some(at) = rest.find("[^") {
            rest = &rest[at + 2..];
            let Some(end) = rest.find(']') else {
                break;
            };
            let label = &rest[..end];
            // A footnote label is one line of at most 999 characters (CommonMark's link
            // label limit), so a `]` further on ends no label.
            if !label.is_empty() && label.len() <= 999 * 4 && !label.contains('\n') {
                let folded = label.split_whitespace().collect::<Vec<_>>().join(" ");
                self.state.note_labels.insert(folded.to_lowercase());
            }
            rest = &rest[end..];
        }
    }

    /// Notes a Markdown heading's slug: the last heading before the next HTML block.
    pub(super) fn heading_before(&mut self, slug: &str) {
        self.state.heading_before = Some(slug.to_string());
    }

    /// The line of `offset` in `text`, counted on from the last offset asked for (the
    /// blocks come in order, so the text is counted about once).
    pub(super) fn line_of(&mut self, text: &str, offset: usize) -> usize {
        let offset = offset.min(text.len());
        let (from, line) = if offset >= self.line_at.0 {
            self.line_at
        } else {
            (0, 1)
        };
        let line = line
            + text.as_bytes()[from..offset]
                .iter()
                .filter(|&&b| b == b'\n')
                .count();
        self.line_at = (offset, line);
        line
    }

    /// Moves what the HTML blocks gave into the document; the blobs stay for the outcome.
    pub(super) fn finish_into(&mut self, doc: &mut Document) {
        doc.assets.append(&mut self.assets);
        doc.facets.embedded.append(&mut self.embedded);
        doc.facets.fields.append(&mut self.fields);
        doc.facets.graphs.append(&mut self.graphs);
        if self.comment_blocks > 0 {
            doc.losses.push(Loss {
                location: "document".into(),
                what: format!(
                    "{} not shown",
                    rezzer_html::plural::count(
                        self.comment_blocks,
                        "HTML comment block is",
                        "HTML comment blocks are"
                    )
                ),
                why: rezzer_model::LossReason::Unsupported,
                severity: rezzer_model::Severity::Info,
            });
        }
    }
}

impl Builder<'_> {
    /// Reads an HTML block that ends at the event being handled; false when it stays a code
    /// block.
    pub(super) fn html_block(&mut self, text: &str) -> bool {
        let Some(html) = self.html.as_mut() else {
            return false;
        };
        if only_comments(text) {
            html.comment_blocks = html.comment_blocks.saturating_add(1);
            return true;
        }
        if hides_text(text) {
            return false;
        }
        let line = self.html_line;
        // The Markdown headings and the HTML ones share one set of slugs.
        html.state.slugs = std::mem::take(&mut self.heading_slugs);
        let input = FragmentInput {
            html: text,
            base: None,
            caps: &html.caps,
            extract_assets: html.extract_assets,
        };
        let read = read_fragment(&input, &mut html.state, self.budget);
        self.heading_slugs = std::mem::take(&mut html.state.slugs);
        let Some(mut body) = read else {
            return false;
        };
        // A block HTML never shows (a `style`, a `title`, a `meta`) gives nothing: as code its
        // text is still there to read, as for a block that is not balanced.
        if body.blocks.is_empty()
            && body.assets.is_empty()
            && body.embedded.is_empty()
            && body.fields.is_empty()
            && body.graphs.is_empty()
            && body.losses.is_empty()
        {
            return false;
        }
        html.assets.append(&mut body.assets);
        html.blobs.append(&mut body.blobs);
        html.embedded.append(&mut body.embedded);
        html.fields.append(&mut body.fields);
        html.graphs.append(&mut body.graphs);
        for mut loss in body.losses {
            loss.location = format!("line {line}: {}", loss.location);
            self.losses.push(loss);
        }
        // The block's footnotes join the file's: one Footnotes section at the end.
        if let Some(defs) = take_footnotes(&mut body.blocks) {
            for def in defs {
                if let Block::Section {
                    anchor: Some(a),
                    blocks,
                    ..
                } = def
                    && let Some(label) = a.0.strip_prefix("fn:")
                {
                    self.footnotes.push((label.to_string(), blocks));
                }
            }
        }
        // A level 1 heading names the file as a Markdown one does (`<h1 align="center">`).
        if self.first_h1.is_none()
            && let Some(text) = body.blocks.iter().find_map(|b| match b {
                Block::Heading {
                    level: 1, inlines, ..
                } => Some(rezzer_model::plain_text(inlines).trim().to_string()),
                _ => None,
            })
            && !text.is_empty()
        {
            self.first_h1 = Some(text);
        }
        // The HTML reader charged its blocks already.
        for b in body.blocks {
            self.place_block(b);
        }
        true
    }

    /// Maps one inline HTML tag: `<br>` to a line break, one whole `<img ...>` tag to a
    /// picture. False when the tag stays literal text.
    pub(super) fn inline_html(&mut self, tag: &str) -> bool {
        let Some(html) = self.html.as_ref() else {
            return false;
        };
        let Some(inline) = inline_tag(tag, &html.caps) else {
            return false;
        };
        self.ensure_inline_leaf();
        // Listed and linked as a Markdown image is.
        if let Inline::Image { target, alt, .. } = &inline {
            self.record_image(target, alt);
        }
        self.push_inline(inline);
        true
    }
}

/// The trailing `Footnotes` section the HTML reader writes for a fragment (no anchor; every
/// block in it a definition), taken out of `blocks`.
fn take_footnotes(blocks: &mut Vec<Block>) -> Option<Vec<Block>> {
    let is_notes = matches!(blocks.last(), Some(Block::Section {
        title: Some(t),
        anchor: None,
        blocks: defs,
        ..
    }) if t == "Footnotes" && defs.iter().all(|d| matches!(d, Block::Section {
        title: None,
        anchor: Some(a),
        ..
    } if a.0.starts_with("fn:"))));
    if !is_notes {
        return None;
    }
    match blocks.pop() {
        Some(Block::Section { blocks, .. }) => Some(blocks),
        _ => None,
    }
}

/// True when `text` holds HTML comments and white space only, at least one comment.
fn only_comments(text: &str) -> bool {
    let mut rest = text;
    let mut any = false;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if rest.is_empty() {
            return any;
        }
        let Some(after) = rest.strip_prefix("<!--") else {
            return false;
        };
        any = true;
        // `<!-->` and `<!--->` end at once, as HTML reads them.
        if let Some(r) = after.strip_prefix('>').or_else(|| after.strip_prefix("->")) {
            rest = r;
            continue;
        }
        let end = [
            after.find("-->").map(|i| i + 3),
            after.find("--!>").map(|i| i + 4),
        ]
        .into_iter()
        .flatten()
        .min();
        match end {
            Some(e) => rest = &after[e..],
            // A comment not closed runs to the end of the text.
            None => return true,
        }
    }
}

/// True when `text` holds markup HTML reads as a comment or drops, whose text it never shows:
/// a processing instruction (`<?php ... ?>`), a declaration (`<!DOCTYPE ...>`) or a CDATA
/// section outside SVG and MathML (`<![CDATA[ ... ]]>`), CommonMark's HTML block types 3 to
/// 5. Such a block stays code, so its text is not lost. A `<?` or `<!` in a script or an
/// attribute counts too; that only keeps the block as code.
fn hides_text(text: &str) -> bool {
    let b = text.as_bytes();
    b.windows(2)
        .enumerate()
        .any(|(i, w)| w == b"<?" || (w == b"<!" && !b[i + 2..].starts_with(b"--")))
}

/// The inline a single `<br>` or `<img ...>` tag stands for: parsed as HTML, it must be one
/// element of that name and nothing else.
fn inline_tag(tag: &str, caps: &htmlparts::Caps) -> Option<Inline> {
    let t = tag.trim();
    let lower = t.get(..4).map(str::to_ascii_lowercase).unwrap_or_default();
    if !(lower.starts_with("<br") || lower == "<img") {
        return None;
    }
    let parsed = htmlparts::parse_fragment(t, caps, &mut || true);
    if parsed.facts.balanced != Some(true) {
        return None;
    }
    let tree = &parsed.tree;
    let root = *tree.children(tree.document()).first()?;
    let [only] = tree.children(root) else {
        return None;
    };
    let e = tree.element(*only)?;
    if e.ns != htmlparts::Ns::Html {
        return None;
    }
    match e.local.as_str() {
        "br" => Some(Inline::LineBreak),
        "img" => {
            let ws = |c: char| c.is_ascii_whitespace();
            let target = tree.attr(*only, "src")?.trim_matches(ws).to_string();
            if target.is_empty() {
                return None;
            }
            let alt = tree.attr(*only, "alt").unwrap_or_default().to_string();
            let title = tree
                .attr(*only, "title")
                .filter(|t| !t.is_empty())
                .map(str::to_string);
            Some(Inline::Image { target, alt, title })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn comment_only_text() {
        assert!(only_comments("<!-- a -->"));
        assert!(only_comments(" <!-- a -->\n<!-- b --!>\n"));
        assert!(only_comments("<!-->"));
        assert!(only_comments("<!-- open to the end"));
        assert!(!only_comments("<!-- a --> b"));
        assert!(!only_comments("<div><!-- a --></div>"));
        assert!(!only_comments(""));
    }

    #[test]
    fn markup_whose_text_html_hides() {
        for hidden in [
            "<?php x ?>",
            "<!DOCTYPE html>",
            "<![CDATA[x]]>",
            "<p><!x></p>",
            "<!",
        ] {
            assert!(hides_text(hidden), "{hidden}");
        }
        for shown in ["<p>a</p>", "<!-- c --><p>a</p>", "<p>a < b</p>"] {
            assert!(!hides_text(shown), "{shown}");
        }
    }

    #[test]
    fn markdown_labels_are_taken_folded() {
        let mut h = Html::new(false);
        h.take_markdown_labels("A[^Note-1] and [^two  words].\n\n[^Note-1]: x\n[^]");
        let taken: BTreeSet<&str> = h.state.note_labels.iter().map(String::as_str).collect();
        assert_eq!(taken, BTreeSet::from(["note-1", "two words"]));
    }

    #[test]
    fn only_one_whole_br_or_img_tag_is_mapped() {
        let caps = htmlparts::Caps::default();
        assert_eq!(inline_tag("<br>", &caps), Some(Inline::LineBreak));
        assert_eq!(inline_tag("<BR />", &caps), Some(Inline::LineBreak));
        assert_eq!(
            inline_tag("<img src=\" a.png \" alt=\"A\">", &caps),
            Some(Inline::Image {
                target: "a.png".into(),
                alt: "A".into(),
                title: None
            })
        );
        for other in [
            "<img alt=\"no source\">",
            "</br>",
            "<kbd>",
            "<bread>",
            "<img",
        ] {
            assert_eq!(inline_tag(other, &caps), None, "{other}");
        }
    }
}

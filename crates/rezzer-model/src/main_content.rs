// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a web page's main content holds, apart from its moved chrome: the one rule the
//! renderer's description and tags and enrich's Overview share, so the two never disagree.
//!
//! The main content is the body without the section that holds the moved chrome
//! ([`Page::moved_chrome_section`]); a page whose chrome did not move is all main content.
//! A paragraph that holds only form field marks is the place of a control, no text of the page
//! ([`only_field_marks`]). The walk uses a stack: a hostile file can nest blocks deeply.

use std::collections::{HashMap, HashSet};

use crate::{Block, Document, FormField, Inline, LayoutKind, Page, SectionKind};

/// The prefix of a form field's anchor (`field:<name>`).
const FIELD: &str = "field:";

impl Page {
    /// The anchor of the section that holds the page's moved chrome (the `outside` landmark),
    /// when the chrome moved.
    pub fn moved_chrome_section(&self) -> Option<&str> {
        self.landmarks
            .iter()
            .find(|l| l.kind == "outside" && l.moved)
            .and_then(|l| l.section.as_ref())
            .map(|a| a.0.as_str())
    }
}

/// True for a table of the document's data: no role (a reader's own table, a summary, has
/// one) and no layout region other than a table (a sheet region read as text or a form is
/// none).
pub fn is_data_table(block: &Block) -> bool {
    matches!(block, Block::Table { role: None, layout, .. }
        if layout.as_ref().is_none_or(|l| l.kind == LayoutKind::Table))
}

/// True when `block` is the section of the moved chrome named `chrome`.
pub fn is_moved_chrome(block: &Block, chrome: Option<&str>) -> bool {
    chrome.is_some_and(|c| matches!(block, Block::Section { anchor: Some(a), .. } if a.0 == c))
}

/// True for inlines that hold only form field marks (`field:` anchor marks) and white space,
/// at least one mark: the place of a control, no text of the page, so no paragraph a count
/// names.
pub fn only_field_marks(list: &[Inline]) -> bool {
    let mut marks = false;
    for i in list {
        match i {
            Inline::AnchorMark { anchor } if anchor.0.starts_with(FIELD) => marks = true,
            Inline::Text { text, .. } if text.trim().is_empty() => {}
            _ => return false,
        }
    }
    marks
}

/// The form of a web page's field anchor: `field:<prefix>form<k>/` of
/// `field:<prefix>form<k>/<name>`; `None` for a field outside any form.
pub fn field_form(anchor: &str) -> Option<&str> {
    let slash = anchor.find('/')?;
    let head = &anchor[..slash];
    let k = head.rfind("form")?;
    let digits = &head[k + 4..];
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| &anchor[..=slash])
}

/// What the main content of a document holds, and the field marks of its moved chrome.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MainContent<'d> {
    /// Headings by level: `headings[l - 1]` for level `l` (1 to 6; deeper levels count as 6).
    pub headings: [usize; 6],
    /// Paragraphs, without those that hold only field marks.
    pub paragraphs: usize,
    /// Data tables ([`is_data_table`]).
    pub tables: usize,
    /// Lists, a nested one too: `[bulleted, numbered]`.
    pub lists: [usize; 2],
    /// Code blocks by language (`""` for none): by count, then by language, those without a
    /// language last.
    pub code: Vec<(&'d str, usize)>,
    /// The field anchors marked in the main content.
    pub main_marks: HashSet<&'d str>,
    /// The field anchors marked in the moved chrome.
    pub chrome_marks: HashSet<&'d str>,
}

impl MainContent<'_> {
    /// All headings of the main content.
    pub fn heading_count(&self) -> usize {
        self.headings.iter().sum()
    }
}

/// Walks the body once: headings and paragraphs of the main content, field marks of both
/// parts. A part section ([`SectionKind::Part`], a forwarded mail or an attachment read
/// inline) is skipped whole: it is no content of the page. Each block and each inline looked
/// at is one step of work.
pub fn main_content(doc: &Document) -> MainContent<'_> {
    let chrome = doc
        .facets
        .page
        .as_ref()
        .and_then(Page::moved_chrome_section);
    let mut out = MainContent::default();
    let mut code: HashMap<&str, usize> = HashMap::new();
    for top in &doc.body {
        let in_chrome = is_moved_chrome(top, chrome);
        let mut stack: Vec<&Block> = vec![top];
        while let Some(b) = stack.pop() {
            crate::work::add(1);
            match b {
                Block::Heading { level, inlines, .. } => {
                    if !in_chrome {
                        let l = usize::from((*level).clamp(1, 6));
                        out.headings[l - 1] += 1;
                    }
                    marks(inlines, in_chrome, &mut out);
                }
                Block::Paragraph { inlines, .. } => {
                    if !in_chrome && !only_field_marks(inlines) {
                        out.paragraphs += 1;
                    }
                    marks(inlines, in_chrome, &mut out);
                }
                Block::Task { inlines, .. } => marks(inlines, in_chrome, &mut out),
                // A part read inline (a forwarded mail, an attachment) is a document of its
                // own, no content of the page.
                Block::Section {
                    kind: SectionKind::Part,
                    ..
                } => {}
                Block::Section { blocks, .. }
                | Block::Quote { blocks, .. }
                | Block::Callout { blocks, .. } => stack.extend(blocks),
                Block::List { items, ordered, .. } => {
                    if !in_chrome {
                        out.lists[usize::from(*ordered)] += 1;
                    }
                    stack.extend(items.iter().flatten());
                }
                Block::Table { rows, .. } => {
                    if !in_chrome && is_data_table(b) {
                        out.tables += 1;
                    }
                    for cell in rows.iter().flatten() {
                        marks(&cell.inlines, in_chrome, &mut out);
                    }
                }
                Block::Code { lang, .. } if !in_chrome => {
                    *code.entry(lang.as_deref().unwrap_or("")).or_default() += 1;
                }
                _ => {}
            }
        }
    }
    crate::work::add(code.len() as u64);
    out.code = code.into_iter().collect();
    // A fixed order, never the hash map's: by count, then by language, none last.
    out.code.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.is_empty().cmp(&b.0.is_empty()))
            .then_with(|| a.0.cmp(b.0))
    });
    out
}

fn marks<'d>(list: &'d [Inline], in_chrome: bool, out: &mut MainContent<'d>) {
    for i in list {
        crate::work::add(1);
        if let Inline::AnchorMark { anchor } = i
            && anchor.0.starts_with(FIELD)
        {
            if in_chrome {
                out.chrome_marks.insert(anchor.0.as_str());
            } else {
                out.main_marks.insert(anchor.0.as_str());
            }
        }
    }
}

/// The form fields of the main content. A web page with moved chrome counts only the fields
/// of its main content (a site's search box is no form of the page): a field whose mark stands
/// in the chrome is left out, and so is a field without a mark (a hidden input) whose form has
/// marks only in the chrome. Any other document counts every field.
pub fn main_content_fields(doc: &Document) -> usize {
    main_content_field_list(doc).len()
}

/// The form fields of the main content, in the facet's order: the ones
/// [`main_content_fields`] counts.
pub fn main_content_field_list(doc: &Document) -> Vec<&FormField> {
    let fields = &doc.facets.fields;
    let moved = doc
        .facets
        .page
        .as_ref()
        .and_then(Page::moved_chrome_section)
        .is_some();
    if fields.is_empty() || !moved {
        return fields.iter().collect();
    }
    let mc = main_content(doc);
    let main_forms: HashSet<&str> = mc.main_marks.iter().filter_map(|a| field_form(a)).collect();
    let chrome_forms: HashSet<&str> = mc
        .chrome_marks
        .iter()
        .filter_map(|a| field_form(a))
        .filter(|f| !main_forms.contains(f))
        .collect();
    fields
        .iter()
        .filter(|f| {
            crate::work::add(1);
            let a = f.anchor.0.as_str();
            if mc.chrome_marks.contains(a) {
                return false;
            }
            mc.main_marks.contains(a) || field_form(a).is_none_or(|k| !chrome_forms.contains(k))
        })
        .collect()
}

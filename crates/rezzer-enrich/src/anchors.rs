// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pass `anchors`: every reference to an anchor must name an anchor of the document.
//!
//! References are the anchors of formulas (with the range an array formula fills and the
//! cells it reads), parameters, rules, graph nodes and edges, annotations and changes.
//!
//! The anchors of a document are the anchors of its blocks (sections included), table cells,
//! `AnchorMark` inlines. Graph node
//! anchors are references into the body, not definitions. A reference resolves when it is one
//! of them. A
//! spreadsheet reference may also name a range or a whole column or row, such as `Sheet!A:A`
//! or `Sheet!A1:C9`: it resolves when its sheet prefix (the text before the `!`, without
//! single quotes; every `!` split is tried) equals the anchor of a section, or for a 3D
//! reference (`Sheet1:Sheet3!A1`) when both end sheets are sections. A defined name
//! (`name:gg`, `name:Sheet1!gg`) resolves when a formula of kind `name` or `lambda` has it as
//! its anchor. A form field (`field:a.b`) resolves when it is a field of the form or the
//! parent of one (`field:a`), as a script reads a group of fields by its name. An external
//! reference (`ext:[1]Sheet1!A1`) points outside the document by
//! definition (the link is listed under Embedded) and is not checked. Everything else that is
//! missing becomes a Warning loss, except references to form fields when the reader cut the
//! form (a `form` Limit loss): those get one Info loss together.

use std::collections::HashSet;

use rezzer_model::{Anchor, Block, Document, FormulaKind, Inline, Loss, LossReason, Severity};

use crate::{Pass, walk};

/// At most this many losses are written; one more loss says how many were left out.
const MAX_LOSSES: usize = 100;

pub(crate) struct Anchors;

impl Pass for Anchors {
    fn name(&self) -> &'static str {
        "anchors"
    }

    fn run(&self, doc: &mut Document) {
        let set = AnchorSet::of(doc);
        let mut missing: Vec<(String, String)> = Vec::new();
        let mut check = |location: String, anchor: &Anchor| {
            if !set.resolves(&anchor.0) {
                missing.push((location, anchor.0.clone()));
            }
        };
        for f in &doc.facets.formulas {
            check(f.anchor.0.clone(), &f.anchor);
            if let Some(range) = &f.range {
                check(f.anchor.0.clone(), range);
            }
            for r in &f.references {
                check(f.anchor.0.clone(), r);
            }
        }
        for p in &doc.facets.parameters {
            check("parameter".into(), &p.anchor);
        }
        for r in &doc.facets.rules {
            check(format!("rule ({})", r.kind), &r.anchor);
        }
        for g in &doc.facets.graphs {
            for n in &g.nodes {
                if let Some(a) = &n.anchor {
                    check(format!("graph {}", g.id), a);
                }
            }
            for e in &g.edges {
                if let Some(a) = &e.anchor {
                    check(format!("graph {}", g.id), a);
                }
            }
        }
        let mut notes: Vec<&rezzer_model::Annotation> = doc.facets.annotations.iter().collect();
        while let Some(n) = notes.pop() {
            if let Some(a) = &n.anchor {
                check(format!("annotation ({})", n.kind), a);
            }
            notes.extend(n.replies.iter());
        }
        for e in &doc.facets.timeline {
            if let Some(a) = &e.anchor {
                check(format!("change ({})", e.kind), a);
            }
        }
        // When the reader cut the form, a reference to a field it did not keep is no sign of a
        // broken file: one loss says so for all of them.
        let form_cut = doc
            .losses
            .iter()
            .any(|l| l.location == "form" && l.why == LossReason::Limit);
        let mut uncut: Option<(usize, String)> = None;
        if form_cut {
            missing.retain(|(location, anchor)| {
                if !anchor.starts_with("field:") {
                    return true;
                }
                match &mut uncut {
                    Some((n, _)) => *n += 1,
                    None => uncut = Some((1, location.clone())),
                }
                false
            });
        }
        let total = missing.len();
        let mut new: Vec<Loss> = missing
            .into_iter()
            .take(MAX_LOSSES)
            .map(|(location, anchor)| Loss {
                location,
                what: format!("reference to {anchor} not found"),
                why: LossReason::Uncertain,
                severity: Severity::Warning,
            })
            .collect();
        if total > MAX_LOSSES {
            new.push(Loss {
                location: "document".into(),
                what: format!(
                    "{} more references to missing anchors are not listed",
                    total - MAX_LOSSES
                ),
                why: LossReason::Uncertain,
                severity: Severity::Warning,
            });
        }
        if let Some((n, first)) = uncut {
            new.push(Loss {
                location: "form".into(),
                what: format!(
                    "{n} {} at form fields that were not kept (the form was cut), the first from \
                     {first}",
                    if n == 1 {
                        "reference points"
                    } else {
                        "references point"
                    }
                ),
                why: LossReason::Uncertain,
                severity: Severity::Info,
            });
        }
        // A loss equal to one already in the document is not added again, so the pass can run
        // twice.
        for loss in new {
            if !doc.losses.contains(&loss) {
                doc.losses.push(loss);
            }
        }
    }
}

/// The anchors of one document.
pub(crate) struct AnchorSet<'a> {
    all: HashSet<&'a str>,
    sections: HashSet<&'a str>,
    /// The anchors of the form fields, sorted, so a parent is found by its prefix.
    fields: Vec<&'a str>,
}

impl<'a> AnchorSet<'a> {
    pub(crate) fn of(doc: &'a Document) -> AnchorSet<'a> {
        let mut set = AnchorSet {
            all: HashSet::new(),
            sections: HashSet::new(),
            fields: Vec::new(),
        };
        set.add_blocks(&doc.body);
        // Defined names have no place in the body; their formula is where they are defined.
        set.all.extend(
            doc.facets
                .formulas
                .iter()
                .filter(|f| matches!(f.kind, Some(FormulaKind::Name | FormulaKind::Lambda)))
                .map(|f| f.anchor.0.as_str()),
        );
        // Form fields have no block either; a parent is looked up by prefix in `resolves`.
        set.fields = doc
            .facets
            .fields
            .iter()
            .map(|f| f.anchor.0.as_str())
            .collect();
        set.fields.sort_unstable();
        set
    }

    fn add_blocks(&mut self, body: &'a [Block]) {
        let mut found: Vec<&'a Anchor> = Vec::new();
        let mut sections: Vec<&'a Anchor> = Vec::new();
        collect(body, &mut found, &mut sections);
        crate::work::add((found.len() + sections.len()) as u64);
        self.all.extend(found.into_iter().map(|a| a.0.as_str()));
        self.sections
            .extend(sections.into_iter().map(|a| a.0.as_str()));
    }

    /// True when `anchor` is an anchor of the document, or a range on a sheet that is.
    pub(crate) fn resolves(&self, anchor: &str) -> bool {
        crate::work::add(1);
        if self.all.contains(anchor) || anchor.starts_with("ext:") {
            return true;
        }
        if anchor.starts_with("field:") {
            // The field itself, or the first field after `<anchor>.` when it is a parent.
            let at = self.fields.partition_point(|f| *f < anchor);
            if self.fields.get(at) == Some(&anchor) {
                return true;
            }
            let child = format!("{anchor}.");
            let at = at + self.fields[at..].partition_point(|f| *f < child.as_str());
            return self.fields.get(at).is_some_and(|f| f.starts_with(&child));
        }
        sheet_prefixes(anchor).iter().any(|sheet| {
            self.sections.contains(sheet.as_str())
                // A 3D reference (`Sheet1:Sheet3!A1`) resolves when both end sheets are there.
                || sheet.split_once(':').is_some_and(|(first, last)| {
                    let quoted = |s: &str| format!("'{}'", s.replace('\'', "''"));
                    let known = |s: &str| {
                        self.sections.contains(s) || self.sections.contains(quoted(s).as_str())
                    };
                    known(first) && known(last)
                })
        })
    }
}

/// Collects every anchor of `body` into `found` (blocks, cells, `AnchorMark` inlines) and the
/// anchors of its sections also into `sections`.
pub(crate) fn collect<'a>(
    body: &'a [Block],
    found: &mut Vec<&'a Anchor>,
    sections: &mut Vec<&'a Anchor>,
) {
    walk::blocks(body, |b| {
        if let Block::Section {
            anchor: Some(a), ..
        } = b
        {
            sections.push(a);
        }
        if let Some(a) = block_anchor(b) {
            found.push(a);
        }
        if let Block::Table { rows, .. } = b {
            found.extend(rows.iter().flatten().filter_map(|c| c.anchor.as_ref()));
        }
        walk::block_inlines(b, |list| {
            walk::inlines(list, |i| {
                if let Inline::AnchorMark { anchor } = i {
                    found.push(anchor);
                }
            });
        });
        true
    });
}

/// The anchor of any block variant.
pub(crate) fn block_anchor(block: &Block) -> Option<&Anchor> {
    match block {
        Block::Section { anchor, .. }
        | Block::Heading { anchor, .. }
        | Block::Paragraph { anchor, .. }
        | Block::List { anchor, .. }
        | Block::Table { anchor, .. }
        | Block::Code { anchor, .. }
        | Block::Spatial { anchor, .. }
        | Block::Quote { anchor, .. }
        | Block::Math { anchor, .. }
        | Block::Media { anchor, .. }
        | Block::Callout { anchor, .. }
        | Block::Rule { anchor }
        | Block::ModelRead { anchor, .. }
        | Block::Task { anchor, .. } => anchor.as_ref(),
    }
}

/// The possible sheet names of a reference like `Sheet!A1`, longest first. A sheet name may
/// itself contain `!` or start with `'` (a file name), and readers write it unquoted, so every
/// `!` split is a candidate. A quoted name (`'My Sheet'!A:A`, `''` read as `'`) is one more.
pub(crate) fn sheet_prefixes(reference: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(rest) = reference.strip_prefix('\'') {
        let mut name = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                if matches!(chars.peek(), Some((_, '\''))) {
                    name.push('\'');
                    chars.next();
                } else {
                    if rest[i + 1..].starts_with('!') {
                        out.push(name.clone());
                    }
                    break;
                }
            } else {
                name.push(c);
            }
        }
    }
    for (i, _) in reference
        .match_indices('!')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if i > 0 {
            out.push(reference[..i].to_string());
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.len()));
    out.dedup();
    out
}

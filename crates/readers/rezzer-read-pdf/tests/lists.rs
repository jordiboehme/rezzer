// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Numbered lists keep the numbers the file shows, on the untagged and the tagged path.

mod common;

use common::{Builder, Page, markdown, pdf, read, show};
use rezzer_model::{Block, plain_text};

/// Every list of `blocks`, in reading order: whether it is ordered, its start and the plain
/// text of each item.
fn lists(blocks: &[Block]) -> Vec<(bool, Option<u32>, Vec<String>)> {
    fn walk(blocks: &[Block], out: &mut Vec<(bool, Option<u32>, Vec<String>)>) {
        for b in blocks {
            match b {
                Block::List {
                    ordered,
                    start,
                    items,
                    ..
                } => {
                    let texts = items
                        .iter()
                        .map(|item| {
                            item.iter()
                                .filter_map(|b| match b {
                                    Block::Paragraph { inlines, .. } => Some(plain_text(inlines)),
                                    _ => None,
                                })
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .collect();
                    out.push((*ordered, *start, texts));
                    for item in items {
                        walk(item, out);
                    }
                }
                Block::Section { blocks, .. }
                | Block::Quote { blocks, .. }
                | Block::Callout { blocks, .. } => walk(blocks, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out);
    out
}

/// The numbered lines of a form, the numbers jumping from 16 to 20: two lists, each starting
/// at its own number.
#[test]
fn numbered_lines_of_a_form_keep_their_numbers() {
    let lines = [
        "16. Plain wages from abroad",
        "20. Quill share",
        "21. Ink share",
        "22. Other share",
    ];
    let mut content = show("F1", 10.0, 72.0, 760.0, "Zorbel form");
    for (k, line) in lines.iter().enumerate() {
        content += &show("F1", 10.0, 72.0, 730.0 - 14.0 * k as f32, line);
    }
    let out = read(&pdf(&[Page::text(content)], ""));
    let found = lists(&out.document.body);
    assert_eq!(
        found,
        vec![
            (true, Some(16), vec!["Plain wages from abroad".to_string()]),
            (
                true,
                Some(20),
                vec![
                    "Quill share".to_string(),
                    "Ink share".to_string(),
                    "Other share".to_string()
                ]
            ),
        ],
        "{:#?}",
        out.document.body
    );
    let md = markdown(&out);
    assert!(md.contains("16. Plain wages from abroad"), "{md}");
    // The second list right after the first takes the other delimiter, so CommonMark keeps
    // the two apart and the second keeps its start.
    assert!(
        md.contains("20) Quill share\n21) Ink share\n22) Other share"),
        "{md}"
    );
}

/// One tagged list (`L`) of items (`LI`), each a label (`Lbl`) and a body (`LBody`) on one
/// line. A label is one marked content, or several when it names more than one piece.
fn tagged_list(items: &[(&[&str], &str)]) -> Vec<u8> {
    let mut b = Builder::default();
    let catalog = b.reserve();
    let tree = b.reserve();
    let kid = b.reserve();
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let mut content = String::new();
    let mut next = 0usize;
    // The marked contents of each item: its label pieces and its body.
    let mut mcids: Vec<(Vec<usize>, usize)> = Vec::new();
    for (k, (label, body)) in items.iter().enumerate() {
        let y = 760.0 - 16.0 * k as f32;
        let mut x = 72.0;
        let mut ids = Vec::new();
        for piece in *label {
            content += &format!(
                "/Lbl <</MCID {next}>> BDC BT /F1 10 Tf 1 0 0 1 {x} {y} Tm ({piece}) Tj ET EMC "
            );
            ids.push(next);
            next += 1;
            x += 6.0 * piece.len() as f32;
        }
        content += &format!(
            "/LBody <</MCID {next}>> BDC BT /F1 10 Tf 1 0 0 1 90 {y} Tm ({body}) Tj ET EMC "
        );
        mcids.push((ids, next));
        next += 1;
    }
    let cs = b.stream("", content.as_bytes());
    let root = b.reserve();
    let list = b.reserve();
    let mut parents: Vec<String> = vec![String::new(); next];
    let mut lis = Vec::new();
    for (labels, body) in &mcids {
        let li = b.reserve();
        // An item without label pieces has no `Lbl`.
        let mut kids = Vec::new();
        if !labels.is_empty() {
            let k: Vec<String> = labels.iter().map(|m| m.to_string()).collect();
            let lbl = b.add(format!(
                "<< /Type /StructElem /S /Lbl /P {li} 0 R /Pg {kid} 0 R /K [{}] >>",
                k.join(" ")
            ));
            for &m in labels {
                parents[m] = format!("{lbl} 0 R");
            }
            kids.push(format!("{lbl} 0 R"));
        }
        let lbody = b.add(format!(
            "<< /Type /StructElem /S /LBody /P {li} 0 R /Pg {kid} 0 R /K [{body}] >>"
        ));
        parents[*body] = format!("{lbody} 0 R");
        kids.push(format!("{lbody} 0 R"));
        b.set(
            li,
            format!(
                "<< /Type /StructElem /S /LI /P {list} 0 R /K [{}] >>",
                kids.join(" ")
            ),
        );
        lis.push(format!("{li} 0 R"));
    }
    b.set(
        list,
        format!(
            "<< /Type /StructElem /S /L /P {root} 0 R /K [{}] >>",
            lis.join(" ")
        ),
    );
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K [{list} 0 R] /ParentTree << /Nums [0 [{}]] >> >>",
            parents.join(" ")
        ),
    );
    b.set(
        kid,
        format!(
            "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] /StructParents 0 \
             /Resources << /Font << /F1 {font} 0 R >> >> /Contents {cs} 0 R >>"
        ),
    );
    b.set(
        tree,
        format!("<< /Type /Pages /Kids [{kid} 0 R] /Count 1 >>"),
    );
    b.set(
        catalog,
        format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> \
             /StructTreeRoot {root} 0 R >>"
        ),
    );
    b.finish(catalog)
}

#[test]
fn a_tagged_list_label_keeps_its_number() {
    let out = read(&tagged_list(&[
        (&["3. "], "Pick a quill"),
        (&["4. "], "Trim the quill"),
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![(
            true,
            Some(3),
            vec!["Pick a quill".to_string(), "Trim the quill".to_string()]
        )],
        "{:#?}",
        out.document.body
    );
    let md = markdown(&out);
    assert!(md.contains("3. Pick a quill\n4. Trim the quill"), "{md}");
}

#[test]
fn a_tagged_list_whose_labels_jump_is_two_lists() {
    let out = read(&tagged_list(&[
        (&["3. "], "Pick a quill"),
        (&["7. "], "Trim the quill"),
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![
            (true, Some(3), vec!["Pick a quill".to_string()]),
            (true, Some(7), vec!["Trim the quill".to_string()]),
        ],
        "{:#?}",
        out.document.body
    );
}

#[test]
fn a_tagged_label_with_its_number_in_its_own_span_keeps_it() {
    // The number and its point are two marked contents of the label.
    let out = read(&tagged_list(&[
        (&["12", ". "], "Pick a quill"),
        (&["13", ". "], "Trim the quill"),
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![(
            true,
            Some(12),
            vec!["Pick a quill".to_string(), "Trim the quill".to_string()]
        )],
        "{:#?}",
        out.document.body
    );
}

/// The lines of one untagged page at a pitch of 14 points, under a title line.
fn untagged_lines(lines: &[&str]) -> Vec<u8> {
    let mut content = show("F1", 10.0, 72.0, 760.0, "Zorbel form");
    for (k, line) in lines.iter().enumerate() {
        content += &show("F1", 10.0, 72.0, 730.0 - 14.0 * k as f32, line);
    }
    pdf(&[Page::text(content)], "")
}

#[test]
fn a_bullet_after_a_numbered_item_starts_a_list_of_its_own() {
    // A bullet is no number of the list before it: it gets no invented number.
    let out = read(&untagged_lines(&["3. Alpha", "- Beta", "4. Gamma"]));
    assert_eq!(
        lists(&out.document.body),
        vec![
            (true, Some(3), vec!["Alpha".to_string()]),
            (false, None, vec!["Beta".to_string()]),
            (true, Some(4), vec!["Gamma".to_string()]),
        ],
        "{:#?}",
        out.document.body
    );
}

#[test]
fn a_tagged_item_without_a_number_after_a_numbered_one_starts_a_list_of_its_own() {
    let out = read(&tagged_list(&[
        (&["3. "], "Pick a quill"),
        (&[], "Trim the quill"),
        (&["4. "], "Dip the quill"),
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![
            (true, Some(3), vec!["Pick a quill".to_string()]),
            (false, None, vec!["Trim the quill".to_string()]),
            (true, Some(4), vec!["Dip the quill".to_string()]),
        ],
        "{:#?}",
        out.document.body
    );
}

/// A number written with a leading zero cannot be a list number (CommonMark drops the zero):
/// the items stay a bullet list with each label as printed as their first text.
#[test]
fn a_label_with_a_leading_zero_keeps_it() {
    let out = read(&untagged_lines(&[
        "07. Plain wages from abroad",
        "08. Quill share",
        "09. Ink share",
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![(
            false,
            None,
            vec![
                "07. Plain wages from abroad".to_string(),
                "08. Quill share".to_string(),
                "09. Ink share".to_string()
            ]
        )],
        "{:#?}",
        out.document.body
    );
    let md = markdown(&out);
    assert!(
        md.contains("- 07\\. Plain wages from abroad\n- 08\\. Quill share\n- 09\\. Ink share"),
        "{md}"
    );
    let out = read(&tagged_list(&[
        (&["07. "], "Pick a quill"),
        (&["08. "], "Trim the quill"),
    ]));
    assert_eq!(
        lists(&out.document.body),
        vec![(
            false,
            None,
            vec![
                "07. Pick a quill".to_string(),
                "08. Trim the quill".to_string()
            ]
        )],
        "{:#?}",
        out.document.body
    );
}

#[test]
fn a_tagged_label_without_a_space_before_its_body_keeps_its_number() {
    let out = read(&tagged_list(&[(&["3."], "Pick a quill")]));
    let found = lists(&out.document.body);
    assert_eq!(found.len(), 1, "{:#?}", out.document.body);
    // Read as a marker the number is the start, else it stays in the item text.
    let (_, start, items) = &found[0];
    assert!(*start == Some(3) || items[0].starts_with("3."), "{found:?}");
}

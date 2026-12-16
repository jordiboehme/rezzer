// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Notes marked with DPUB-ARIA or `epub:type` become footnotes (spec 15, R34). Every note's
//! text ends in exactly one place: the footnote, or the body where the note stays.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{
    Block, Completeness, Confidence, Detection, Document, FormatId, Inline, SourceInfo, plain_text,
};
use rezzer_render::{RenderOptions, render};

fn input<'a>(bytes: &'a [u8], caps: &'a Caps) -> BodyInput<'a> {
    BodyInput {
        bytes,
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: None,
        resolver: None,
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    }
}

fn read(html: &str) -> Body {
    read_with(html, |_| {})
}

fn read_with(html: &str, set: impl FnOnce(&mut BodyInput<'_>)) -> Body {
    let caps = Caps::default();
    let mut i = input(html.as_bytes(), &caps);
    set(&mut i);
    read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn doc(blocks: Vec<Block>) -> Document {
    let mut d = Document::new(SourceInfo {
        path: None,
        name: "page.html".into(),
        sha256: "00".into(),
        size: 1,
        format: FormatId::Html,
        detection: Detection {
            confidence: Confidence::Certain,
            evidence: "test".into(),
        },
        modified: None,
        created: None,
        downloaded_from: None,
        file_tags: Vec::new(),
        encoding: None,
        reader: None,
    });
    d.body = blocks;
    d
}

fn markdown(blocks: &[Block]) -> String {
    let opts = RenderOptions {
        generated_at: "2026-10-20T12:00:00Z".into(),
        rezzer_version: "0.1.0".into(),
        ..RenderOptions::default()
    };
    render(&doc(blocks.to_vec()), Completeness::Complete, &opts)
}

fn walk<'a>(blocks: &'a [Block], f: &mut dyn FnMut(&'a Block)) {
    for b in blocks {
        f(b);
        match b {
            Block::Section { blocks, .. }
            | Block::Quote { blocks, .. }
            | Block::Callout { blocks, .. } => walk(blocks, f),
            Block::List { items, .. } => items.iter().for_each(|i| walk(i, f)),
            _ => {}
        }
    }
}

fn inlines_of(b: &Block) -> &[Inline] {
    match b {
        Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => inlines,
        _ => &[],
    }
}

fn note_refs_in(list: &[Inline], out: &mut Vec<String>) {
    for i in list {
        match i {
            Inline::FootnoteRef { id } => out.push(id.clone()),
            Inline::Link { inlines, .. } => note_refs_in(inlines, out),
            _ => {}
        }
    }
}

/// The ids of the footnote references, in order.
fn note_refs(blocks: &[Block]) -> Vec<String> {
    let mut out = Vec::new();
    walk(blocks, &mut |b| note_refs_in(inlines_of(b), &mut out));
    out
}

/// The footnote definitions: (anchor, text), in order.
fn notes(blocks: &[Block]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    walk(blocks, &mut |b| {
        if let Block::Section {
            title: None,
            anchor: Some(a),
            blocks,
            ..
        } = b
            && a.0.starts_with("fn:")
        {
            let mut text = Vec::new();
            walk(blocks, &mut |x| {
                let t = plain_text(inlines_of(x));
                if !t.is_empty() {
                    text.push(t);
                }
            });
            out.push((a.0.clone(), text.join(" / ")));
        }
    });
    out
}

/// Plain links: (text, target).
fn links(blocks: &[Block]) -> Vec<(String, String)> {
    fn of(list: &[Inline], out: &mut Vec<(String, String)>) {
        for i in list {
            if let Inline::Link {
                target, inlines, ..
            } = i
            {
                out.push((plain_text(inlines), target.clone()));
                of(inlines, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut |b| of(inlines_of(b), &mut out));
    out
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

fn loss_texts(body: &Body) -> Vec<String> {
    body.losses.iter().map(|l| l.what.clone()).collect()
}

/// A pandoc page: references with `doc-noteref`, an endnote list in `doc-endnotes` with back
/// links, and one `aside` footnote.
const PANDOC: &str = "<h1>T</h1>\
    <p>Text<a href=\"#fn1\" class=\"footnote-ref\" id=\"fnref1\" role=\"doc-noteref\"><sup>1</sup></a> \
    more<a href=\"#fn2\" class=\"footnote-ref\" id=\"fnref2\" role=\"doc-noteref\"><sup>2</sup></a> \
    and<a href=\"#side\" role=\"doc-noteref\">[3]</a>.</p>\
    <aside id=\"side\" role=\"doc-footnote\"><p>Aside note.</p></aside>\
    <p>After.</p>\
    <section id=\"footnotes\" class=\"footnotes\" role=\"doc-endnotes\"><hr><ol>\
    <li id=\"fn1\"><p>First note.<a href=\"#fnref1\" class=\"footnote-back\" role=\"doc-backlink\">\u{21a9}\u{fe0e}</a></p></li>\
    <li id=\"fn2\"><p>Second note with <a href=\"https://e.org/\">a link</a>.<a href=\"#fnref2\" role=\"doc-backlink\">\u{21a9}</a></p></li>\
    </ol></section>";

#[test]
fn dpub_notes_become_footnotes() {
    let body = read(PANDOC);
    assert_eq!(note_refs(&body.blocks), ["fn1", "fn2", "side"]);
    assert_eq!(
        notes(&body.blocks),
        [
            ("fn:side".to_string(), "Aside note.".to_string()),
            ("fn:fn1".to_string(), "First note.".to_string()),
            ("fn:fn2".to_string(), "Second note with a link.".to_string()),
        ]
    );
    let md = markdown(&body.blocks);
    assert!(md.contains("Text[^fn1] more[^fn2] and[^side]."), "{md}");
    assert!(md.contains("[^fn1]: First note."), "{md}");
    assert!(
        md.contains("[^fn2]: Second note with [a link](https://e.org/)."),
        "{md}"
    );
    assert!(md.contains("[^side]: Aside note."), "{md}");
    // Each note's text once; the back links are gone, the other link in a note stays.
    for t in ["First note.", "Second note with", "Aside note."] {
        assert_eq!(count(&md, t), 1, "{t}: {md}");
    }
    assert!(!md.contains('\u{21a9}'), "{md}");
    // The endnote list is replaced by a count line; the rule before it stays.
    assert!(md.contains("2 notes are written as footnotes"), "{md}");
    // A reference text that is only a marker is not kept beside the reference.
    assert!(!md.contains("[3]"), "{md}");
    assert!(body.losses.is_empty(), "{:?}", body.losses);
}

#[test]
fn epub_type_marks_count_too() {
    // Standard Ebooks: `epub:type` and DPUB roles on the reference, the list and the items.
    let page = "<p>Word<a href=\"#note-1\" id=\"noteref-1\" epub:type=\"noteref\">1</a>.</p>\
        <section id=\"endnotes\" epub:type=\"endnotes\"><h2>Endnotes</h2><ol>\
        <li id=\"note-1\" epub:type=\"endnote\"><p>Endnote one. \
        <a href=\"#noteref-1\" epub:type=\"backlink\">\u{21a9}</a></p></li></ol></section>";
    let body = read(page);
    assert_eq!(note_refs(&body.blocks), ["note-1"]);
    assert_eq!(
        notes(&body.blocks),
        [("fn:note-1".to_string(), "Endnote one.".to_string())]
    );
    let md = markdown(&body.blocks);
    assert!(md.contains("1 note is written as a footnote"), "{md}");
    assert!(md.contains("## Endnotes"), "{md}");
}

#[test]
fn epub_type_is_read_on_the_xml_path() {
    let page = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\
        <head><title>x</title></head><body>\
        <p>Word<a href=\"#n1\" epub:type=\"noteref\">1</a>.</p>\
        <aside id=\"n1\" epub:type=\"footnote\"><p>XML note.</p></aside></body></html>";
    let body = read_with(page, |i| i.name = "page.xhtml");
    assert_eq!(body.page.parser, "xml", "{:?}", body.losses);
    assert_eq!(note_refs(&body.blocks), ["n1"]);
    assert_eq!(
        notes(&body.blocks),
        [("fn:n1".to_string(), "XML note.".to_string())]
    );
}

#[test]
fn wikipedia_references_stay_links() {
    let page = "<p>Claim<sup id=\"cite_ref-1\" class=\"reference\">\
        <a href=\"#cite_note-1\">[1]</a></sup>.</p>\
        <h2>References</h2><ol class=\"references\">\
        <li id=\"cite_note-1\"><span class=\"mw-cite-backlink\"><a href=\"#cite_ref-1\">^</a></span> \
        <span class=\"reference-text\">Ref text.</span></li></ol>";
    let body = read(page);
    assert!(note_refs(&body.blocks).is_empty());
    assert!(notes(&body.blocks).is_empty());
    assert_eq!(
        links(&body.blocks),
        [
            ("[1]".to_string(), "#references".to_string()),
            ("^".to_string(), "#references".to_string()),
        ]
    );
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Ref text."), 1, "{md}");
    // The caret link is a link whose text is `^`, no footnote.
    assert!(!md.replace("[^](", "").contains("[^"), "{md}");
    assert!(!md.contains("written as footnotes"), "{md}");
}

#[test]
fn two_bodies_with_note_1_do_not_collide() {
    let caps = Caps::default();
    let budget = Budget::new(Limits::default());
    let mut state = BodyState::default();
    let page = |t: &str| {
        format!(
            "<p>{t}<a href=\"#1\" role=\"doc-noteref\">1</a>.</p>\
             <div id=\"1\" role=\"doc-footnote\"><p>Note of {t}.</p></div>"
        )
    };
    let (first, second) = (page("one"), page("two"));
    let a = read_body(&input(first.as_bytes(), &caps), &mut state, &budget);
    let mut i = input(second.as_bytes(), &caps);
    i.anchor_prefix = "m2/";
    let b = read_body(&i, &mut state, &budget);
    assert_eq!(note_refs(&a.blocks), ["1"]);
    assert_eq!(note_refs(&b.blocks), ["m2/1"]);
    assert_eq!(notes(&a.blocks)[0].0, "fn:1");
    assert_eq!(notes(&b.blocks)[0].0, "fn:m2/1");
    let mut blocks = a.blocks;
    blocks.extend(b.blocks);
    let md = markdown(&blocks);
    assert!(md.contains("[^1]: Note of one."), "{md}");
    assert!(md.contains("[^m2/1]: Note of two."), "{md}");
    assert!(md.contains("one[^1]."), "{md}");
    assert!(md.contains("two[^m2/1]."), "{md}");
}

#[test]
fn a_reference_to_a_missing_note_stays_a_link_with_a_loss() {
    let page = "<h1>T</h1><p>See<a href=\"#nope\" role=\"doc-noteref\">1</a>.</p>";
    let body = read(page);
    assert!(note_refs(&body.blocks).is_empty());
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "See1."), 1, "{md}");
    let losses = loss_texts(&body);
    assert!(
        losses
            .iter()
            .any(|l| l.contains("1 note reference names") && l.contains("stays a link")),
        "{losses:?}"
    );
}

#[test]
fn a_note_no_reference_points_at_stays_in_place() {
    let page = "<h1>T</h1><p>Before.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p>Lonely note.</p></aside><p>After.</p>";
    let body = read(page);
    assert!(notes(&body.blocks).is_empty());
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Lonely note."), 1, "{md}");
    let before = md.find("Before.").expect("before");
    let lonely = md.find("Lonely note.").expect("note");
    let after = md.find("After.").expect("after");
    assert!(before < lonely && lonely < after, "{md}");
    assert!(body.losses.is_empty(), "{:?}", body.losses);
    // As a plain aside reads.
    let plain =
        read("<h1>T</h1><p>Before.</p><aside id=\"n\"><p>Lonely note.</p></aside><p>After.</p>");
    assert_eq!(markdown(&plain.blocks), md);
}

#[test]
fn two_references_to_one_note_give_one_footnote() {
    let page = "<p>A<a href=\"#n\" role=\"doc-noteref\">1</a> B<a href=\"#n\" role=\"doc-noteref\">1</a>.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p>Shared note.</p></aside>";
    let body = read(page);
    assert_eq!(note_refs(&body.blocks), ["n", "n"]);
    assert_eq!(notes(&body.blocks).len(), 1);
    assert_eq!(count(&markdown(&body.blocks), "Shared note."), 1);
}

#[test]
fn a_reference_inside_a_note_points_at_another_footnote() {
    let page = "<p>A<a href=\"#a\" role=\"doc-noteref\">1</a>.</p>\
        <aside id=\"a\" role=\"doc-footnote\"><p>Note a, see<a href=\"#b\" role=\"doc-noteref\">2</a>.</p></aside>\
        <aside id=\"b\" role=\"doc-footnote\"><p>Note b.</p></aside>";
    let body = read(page);
    assert_eq!(note_refs(&body.blocks), ["a", "b"]);
    let md = markdown(&body.blocks);
    assert!(md.contains("[^a]: Note a, see[^b]."), "{md}");
    assert!(md.contains("[^b]: Note b."), "{md}");
    assert_eq!(count(&md, "Note b."), 1, "{md}");
}

#[test]
fn a_note_in_a_table_cell_stays_in_the_cell() {
    let page = "<h1>T</h1><table><tr><th>H</th></tr><tr><td>Cell<a href=\"#c\" role=\"doc-noteref\">1</a>\
        <div id=\"c\" role=\"doc-footnote\">Cell note.</div></td></tr></table>";
    let body = read(page);
    assert!(note_refs(&body.blocks).is_empty());
    assert!(notes(&body.blocks).is_empty());
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Cell note."), 1, "{md}");
    assert!(
        loss_texts(&body)
            .iter()
            .any(|l| l.contains("1 note reference names")),
        "{:?}",
        body.losses
    );
}

#[test]
fn a_note_in_a_heading_stays_in_the_heading() {
    let page = "<h1>Title<div id=\"h\" role=\"doc-footnote\">Heading note.</div></h1>\
        <p>Text<a href=\"#h\" role=\"doc-noteref\">1</a>.</p>";
    let body = read(page);
    assert!(notes(&body.blocks).is_empty());
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Heading note."), 1, "{md}");
}

#[test]
fn a_note_inside_a_note_stays_in_the_outer_one() {
    let page = "<p>A<a href=\"#o\" role=\"doc-noteref\">1</a> B<a href=\"#i\" role=\"doc-noteref\">2</a>.</p>\
        <aside id=\"o\" role=\"doc-footnote\"><p>Outer.</p>\
        <aside id=\"i\" role=\"doc-footnote\"><p>Inner.</p></aside></aside>";
    let body = read(page);
    assert_eq!(note_refs(&body.blocks), ["o"]);
    let defs = notes(&body.blocks);
    assert_eq!(defs.len(), 1, "{defs:?}");
    assert_eq!(defs[0].0, "fn:o");
    assert!(defs[0].1.contains("Inner."), "{defs:?}");
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Outer."), 1, "{md}");
    assert_eq!(count(&md, "Inner."), 1, "{md}");
    assert!(
        loss_texts(&body)
            .iter()
            .any(|l| l.contains("1 note reference names")),
        "{:?}",
        body.losses
    );
}

#[test]
fn back_links_go_only_when_they_point_at_a_reference() {
    let page = "<h2><a href=\"#toc\" role=\"doc-backlink\">Part</a></h2>\
        <p id=\"toc\">Text<a href=\"#n\" id=\"r\" role=\"doc-noteref\">1</a>.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p>Note \
        <a href=\"#r\" role=\"doc-backlink\">back</a> \
        <a href=\"#toc\" role=\"doc-backlink\">top</a> \
        <a href=\"https://e.org/\">site</a>.</p></aside>";
    let body = read(page);
    let md = markdown(&body.blocks);
    assert!(!md.contains("back"), "{md}");
    assert!(md.contains("[top]("), "{md}");
    assert!(md.contains("[site](https://e.org/)"), "{md}");
    // The heading's back link to the contents stays a link.
    assert!(md.contains("[Part]("), "{md}");
}

#[test]
fn labels_are_the_note_id_when_valid_else_numbered() {
    let page = "<p>A<a href=\"#note-2\" role=\"doc-noteref\">1</a> \
        B<a href=\"#n%5B1%5D\" role=\"doc-noteref\">2</a> \
        C<a href=\"#a%20b\" role=\"doc-noteref\">3</a>.</p>\
        <aside id=\"note-2\" role=\"doc-footnote\"><p>Valid.</p></aside>\
        <aside id=\"n[1]\" role=\"doc-footnote\"><p>Brackets.</p></aside>\
        <aside id=\"a b\" role=\"doc-footnote\"><p>Space.</p></aside>";
    let body = read(page);
    // The second note would be `note-2`, which the page's own id took.
    assert_eq!(note_refs(&body.blocks), ["note-2", "note-3", "note-4"]);
    let md = markdown(&body.blocks);
    assert!(md.contains("[^note-3]: Brackets."), "{md}");
    assert!(md.contains("[^note-4]: Space."), "{md}");
}

#[test]
fn a_reference_that_says_more_than_a_marker_keeps_its_text() {
    let page = "<p>As in <a href=\"#k\" role=\"doc-noteref\">see Kant</a>.</p>\
        <aside id=\"k\" role=\"doc-footnote\"><p>Kant note.</p></aside>";
    let md = markdown(&read(page).blocks);
    assert!(md.contains("As in see Kant[^k]."), "{md}");
}

#[test]
fn an_endnote_list_with_items_no_reference_points_at_keeps_them() {
    let page = "<p>A<a href=\"#e1\" role=\"doc-noteref\">1</a> B<a href=\"#e3\" role=\"doc-noteref\">3</a>.</p>\
        <section role=\"doc-endnotes\"><ol>\
        <li id=\"e1\"><p>End one.</p></li>\
        <li id=\"e2\"><p>End two.</p></li>\
        <li id=\"e3\"><p>End three.</p></li></ol></section>";
    let body = read(page);
    assert_eq!(
        note_refs(&body.blocks).len(),
        4,
        "the list points at its moved notes"
    );
    let md = markdown(&body.blocks);
    for t in ["End one.", "End two.", "End three."] {
        assert_eq!(count(&md, t), 1, "{t}: {md}");
    }
    // The numbers hold: the moved items point at their footnotes.
    assert!(md.contains("1. [^e1]"), "{md}");
    assert!(md.contains("2. End two."), "{md}");
    assert!(md.contains("3. [^e3]"), "{md}");
    assert!(!md.contains("written as footnotes"), "{md}");
    assert!(
        loss_texts(&body)
            .iter()
            .any(|l| l.contains("1 item of a list with notes")),
        "{:?}",
        body.losses
    );
}

#[test]
fn notes_with_the_chrome_moved_stay_once() {
    let page = "<header><p>Site</p></header><main><h1>T</h1>\
        <p>Text<a href=\"#m\" role=\"doc-noteref\">1</a> \
        and<a href=\"#f\" role=\"doc-noteref\">2</a>.</p>\
        <aside id=\"m\" role=\"doc-footnote\"><p>Main note.</p></aside></main>\
        <footer><div id=\"f\" role=\"doc-footnote\"><p>Footer note.</p></div><p>Legal</p></footer>";
    let body = read_with(page, |i| i.chrome = Chrome::Move);
    assert_eq!(note_refs(&body.blocks), ["m", "f"]);
    let md = markdown(&body.blocks);
    assert_eq!(count(&md, "Main note."), 1, "{md}");
    assert_eq!(count(&md, "Footer note."), 1, "{md}");
    assert!(md.contains("[^m]: Main note."), "{md}");
    assert!(md.contains("[^f]: Footer note."), "{md}");
}

#[test]
fn notes_never_show_control_values() {
    let page = "<p>A<a href=\"#n\" role=\"doc-noteref\">1</a>.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p>Pw <input type=\"password\" value=\"s3cret-pw\"> \
        <input type=\"hidden\" name=\"csrf\" value=\"tok-123\"></p></aside>";
    let body = read(page);
    assert_eq!(notes(&body.blocks).len(), 1);
    let all = format!(
        "{}{:?}{:?}{:?}",
        markdown(&body.blocks),
        body.blocks,
        body.losses,
        body.fields
    );
    assert!(!all.contains("s3cret-pw"));
    assert!(!all.contains("tok-123"));
}

/// The work of a page with `n` references and `n` notes.
fn notes_work(n: usize) -> (Body, u64) {
    let mut page = String::from("<h1>T</h1><p>");
    for k in 0..n {
        page.push_str(&format!("w<a href=\"#n{k}\" role=\"doc-noteref\">{k}</a> "));
    }
    page.push_str("</p><section role=\"doc-endnotes\"><ol>");
    for k in 0..n {
        page.push_str(&format!(
            "<li id=\"n{k}\"><p>Note {k}.<a href=\"#x\" role=\"doc-backlink\">b</a></p></li>"
        ));
    }
    page.push_str("</ol></section>");
    let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let body = read(&page);
    let after = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    (body, after - before)
}

#[test]
fn many_references_and_notes_take_linear_work() {
    let (small_body, small) = notes_work(2_000);
    let (big_body, big) = notes_work(4_000);
    assert_eq!(note_refs(&small_body.blocks).len(), 2_000);
    assert_eq!(notes(&big_body.blocks).len(), 4_000);
    if htmlparts::work_steps().is_some() {
        // Twice the notes, about twice the work: no lookup per pair of notes.
        assert!(big <= small * 9 / 4, "{small} -> {big}");
    }
}

#[test]
fn an_endnote_list_mark_counts_up_to_three_levels_above_the_list() {
    let page = |wrappers: usize| {
        format!(
            "<p>A<a href=\"#e\" role=\"doc-noteref\">1</a>.</p><section role=\"doc-endnotes\">{}\
             <ol><li id=\"e\"><p>End.</p></li></ol>{}</section>",
            "<div>".repeat(wrappers),
            "</div>".repeat(wrappers)
        )
    };
    // `htmlparts::ENDNOTES_CLIMB` levels: the section is 3 above the list.
    assert_eq!(htmlparts::ENDNOTES_CLIMB, 3);
    let near = read(&page(2));
    assert_eq!(notes(&near.blocks).len(), 1);
    // One more wrapper: the list is too far below the mark, its item is no note.
    let far = read(&page(3));
    assert!(notes(&far.blocks).is_empty());
    let md = markdown(&far.blocks);
    assert_eq!(count(&md, "End."), 1, "{md}");
}

#[test]
fn labels_differ_also_when_case_is_folded() {
    // Markdown matches footnote labels without case: `a` and `A`, or an own `NOTE-1` and a
    // made `note-1`, would be one label.
    let page = "<p>A<a href=\"#a\" role=\"doc-noteref\">1</a> \
        B<a href=\"#A\" role=\"doc-noteref\">2</a> \
        C<a href=\"#NOTE-1\" role=\"doc-noteref\">3</a> \
        D<a href=\"#x%20y\" role=\"doc-noteref\">4</a>.</p>\
        <aside id=\"a\" role=\"doc-footnote\"><p>Small a.</p></aside>\
        <aside id=\"A\" role=\"doc-footnote\"><p>Big A.</p></aside>\
        <aside id=\"NOTE-1\" role=\"doc-footnote\"><p>Own.</p></aside>\
        <aside id=\"x y\" role=\"doc-footnote\"><p>Made.</p></aside>";
    let body = read(page);
    let refs = note_refs(&body.blocks);
    assert_eq!(refs, ["a", "note-2", "NOTE-1", "note-4"]);
    let folded: std::collections::BTreeSet<String> =
        refs.iter().map(|r| r.to_lowercase()).collect();
    assert_eq!(folded.len(), 4, "{refs:?}");
    let md = markdown(&body.blocks);
    assert!(md.contains("[^note-2]: Big A."), "{md}");
    assert!(md.contains("[^note-4]: Made."), "{md}");
}

#[test]
fn the_footnotes_section_is_no_heading_for_body_links() {
    // A body with no heading (a mail part): a link to a body id stays text, as without notes;
    // a reference that stays a link and a kept back link do too.
    let page = "<p id=\"top\">Intro.</p><p>See <a href=\"#top\">the intro</a>.\
        A<a href=\"#n\" id=\"r\" role=\"doc-noteref\">1</a> \
        B<a href=\"#other\" role=\"doc-noteref\">2</a>.</p>\
        <p id=\"other\">Other.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p>Note <a href=\"#top\" role=\"doc-backlink\">up</a>.</p></aside>";
    let body = read(page);
    assert_eq!(note_refs(&body.blocks), ["n"]);
    let md = markdown(&body.blocks);
    assert!(md.contains("See the intro."), "{md}");
    assert!(!md.contains("(#footnotes)"), "{md}");
    assert!(md.contains("B2."), "{md}");
    assert!(md.contains("[^n]: Note up."), "{md}");
    let plain = read("<p id=\"top\">Intro.</p><p>See <a href=\"#top\">the intro</a>.</p>");
    assert!(markdown(&plain.blocks).contains("See the intro."));
}

#[test]
fn a_link_into_a_footnote_lands_on_the_footnotes() {
    let page = "<h1>T</h1><p>A<a href=\"#n\" role=\"doc-noteref\">1</a> \
        <a href=\"#inner\">jump</a>.</p>\
        <aside id=\"n\" role=\"doc-footnote\"><p id=\"inner\">Inner.</p></aside>";
    let md = markdown(&read(page).blocks);
    assert!(md.contains("[jump](#footnotes)"), "{md}");
}

/// The clock readings of a read of `html` with a counted clock, with no limit.
fn reads(html: &str) -> u64 {
    use std::time::Duration;
    let caps = Caps::default();
    let clock = rezzer_limits::Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::from_secs(1_000_000),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, rezzer_limits::CancelToken::default(), clock.clone());
    read_body(
        &input(html.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    );
    clock.reads()
}

#[test]
fn note_references_are_looked_up_on_the_link_clock() {
    // References that name no note: each address is looked up once by the plan and once more
    // as a link of the link pass, so 64 more read the clock once more in each; 64 more plain
    // links read it once more. References the plan resolved are written from its label, with
    // no reading of their own: 64 more to one note read nothing more than their nodes.
    let page = |k: usize, link: &dyn Fn(usize) -> String| {
        let mut p = String::from("<p>");
        for i in 0..k {
            p.push_str(&link(i));
        }
        p.push_str("</p><aside id=\"n\" role=\"doc-footnote\"><p>N.</p></aside>");
        p
    };
    let missing = |i: usize| format!("w<a href=\"#x{i}\" role=\"doc-noteref\">1</a> ");
    let plain = |i: usize| format!("w<a href=\"#x{i}\">1</a> ");
    let named = |_: usize| "w<a href=\"#n\" role=\"doc-noteref\">1</a> ".to_string();
    let unnamed = |_: usize| "w<b>1</b> ".to_string();
    let refs = reads(&page(128, &missing)) - reads(&page(64, &missing));
    let links = reads(&page(128, &plain)) - reads(&page(64, &plain));
    assert_eq!(refs, links + 1, "refs {refs}, links {links}");
    let named = reads(&page(128, &named)) - reads(&page(64, &named));
    let bold = reads(&page(128, &unnamed)) - reads(&page(64, &unnamed));
    assert_eq!(named, bold, "named {named}, bold {bold}");
}

/// The read of `html` with a counted clock that stops at `limit` readings.
fn timed(html: &str, limit: u64) -> Body {
    use std::time::Duration;
    let caps = Caps::default();
    let clock = rezzer_limits::Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::from_millis(limit),
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, rezzer_limits::CancelToken::default(), clock.clone());
    read_body(
        &input(html.as_bytes(), &caps),
        &mut BodyState::default(),
        &budget,
    )
}

#[test]
fn at_every_time_limit_references_and_footnotes_come_in_pairs() {
    let total = reads(PANDOC);
    let mut moved_somewhere = 0;
    for limit in 0..=total + 1 {
        let body = timed(PANDOC, limit);
        let refs: std::collections::BTreeSet<String> =
            note_refs(&body.blocks).into_iter().collect();
        let defs: Vec<String> = notes(&body.blocks)
            .into_iter()
            .map(|(a, _)| a.trim_start_matches("fn:").to_string())
            .collect();
        let def_set: std::collections::BTreeSet<String> = defs.iter().cloned().collect();
        // A note moves only with a reference to it, a reference stands only with its note.
        assert_eq!(refs, def_set, "limit {limit}");
        assert_eq!(defs.len(), def_set.len(), "limit {limit}");
        moved_somewhere += usize::from(!defs.is_empty());
        let md = markdown(&body.blocks);
        for t in ["First note.", "Second note with", "Aside note."] {
            assert!(count(&md, t) <= 1, "limit {limit}, {t}: {md}");
        }
        // The count line counts moved notes only.
        if md.contains("notes are written as footnotes") {
            assert!(
                md.contains("2 notes are written as footnotes"),
                "limit {limit}: {md}"
            );
            assert!(
                def_set.contains("fn1") && def_set.contains("fn2"),
                "limit {limit}"
            );
        }
        // With no stop, all of it is there.
        if limit > total {
            assert_eq!(defs.len(), 3, "{md}");
        }
    }
    assert!(moved_somewhere > 0);
}

#[test]
fn a_late_read_still_pairs_references_with_their_footnotes() {
    // A limit of 0 readings: the read is late before the walk, the plan runs on a cancel
    // only, and the link pass stops at its first reading.
    let body = timed(PANDOC, 0);
    let refs = note_refs(&body.blocks);
    let defs = notes(&body.blocks);
    assert_eq!(refs.len(), defs.len(), "{refs:?} {defs:?}");
    let md = markdown(&body.blocks);
    for t in ["First note.", "Aside note."] {
        assert!(count(&md, t) <= 1, "{md}");
    }
}

#[test]
fn at_every_element_limit_references_and_footnotes_come_in_pairs() {
    let caps = Caps::default();
    for max_elements in 0..80 {
        let budget = Budget::new(Limits {
            max_elements,
            ..Limits::default()
        });
        let body = read_body(
            &input(PANDOC.as_bytes(), &caps),
            &mut BodyState::default(),
            &budget,
        );
        let refs: std::collections::BTreeSet<String> =
            note_refs(&body.blocks).into_iter().collect();
        let defs: std::collections::BTreeSet<String> = notes(&body.blocks)
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .map(|(a, _)| a.trim_start_matches("fn:").to_string())
            .collect();
        assert_eq!(refs, defs, "max_elements {max_elements}");
        assert_eq!(
            notes(&body.blocks).len(),
            defs.len(),
            "no empty definition, max_elements {max_elements}"
        );
        let md = markdown(&body.blocks);
        for t in ["First note.", "Second note with", "Aside note."] {
            assert!(count(&md, t) <= 1, "max_elements {max_elements}: {md}");
        }
    }
}

/// The work of a read that is late from the start (a time limit of 0 readings), with a base
/// of `dirs` folders: `n` links to `n` notes, as note references or as plain links.
fn late_work(n: usize, role: &str, dirs: usize) -> (Body, u64) {
    use std::time::Duration;
    let mut page = String::from("<p>");
    for k in 0..n {
        page.push_str(&format!("w<a href=\"#n{k}\"{role}>{k}</a> "));
    }
    page.push_str("</p>");
    for k in 0..n {
        page.push_str(&format!(
            "<aside id=\"n{k}\" role=\"doc-footnote\"><p>Note {k}.</p></aside>"
        ));
    }
    let base = format!("https://example.com/{}index.html", "d/".repeat(dirs));
    let caps = Caps::default();
    let mut i = input(page.as_bytes(), &caps);
    i.base = Some(&base);
    let clock = rezzer_limits::Clock::steps(Duration::from_millis(1));
    let limits = Limits {
        max_time: Duration::ZERO,
        ..Limits::default()
    };
    let budget = Budget::with_clock(limits, rezzer_limits::CancelToken::default(), clock.clone());
    let before = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    let body = read_body(&i, &mut BodyState::default(), &budget);
    let after = htmlparts::work_steps().unwrap_or(0) + rezzer_html::work_steps().unwrap_or(0);
    (body, after - before)
}

#[test]
fn a_late_read_looks_up_no_note_reference() {
    let role = " role=\"doc-noteref\"";
    let mut base_work = Vec::new();
    for n in [200, 400] {
        let (body, long) = late_work(n, role, 2_000);
        let (_, short) = late_work(n, role, 1);
        let (_, links_long) = late_work(n, "", 2_000);
        let (_, links_short) = late_work(n, "", 1);
        // Nothing is looked up past the limit: the notes stay in place, the references stay
        // links, and each note is written once.
        assert!(note_refs(&body.blocks).is_empty());
        assert!(notes(&body.blocks).is_empty());
        let md = markdown(&body.blocks);
        assert_eq!(count(&md, &format!("Note {}.", n - 1)), 1);
        base_work.push((long.abs_diff(short), links_long.abs_diff(links_short)));
    }
    if htmlparts::work_steps().is_some() {
        // The long base costs what it costs with plain links, whatever the count: no
        // address is resolved against it per reference.
        for (refs, links) in &base_work {
            assert!(refs.abs_diff(*links) < 1_000, "{base_work:?}");
        }
        assert!(base_work[1].0 <= base_work[0].0 + 1_000, "{base_work:?}");
    }
}

#[test]
fn a_note_id_is_its_label_up_to_the_byte_limit() {
    assert_eq!(rezzer_html::MAX_LABEL_BYTES, 64);
    let page = |id: &str| {
        format!(
            "<p>A<a href=\"#{id}\" role=\"doc-noteref\">1</a>.</p>\
             <aside id=\"{id}\" role=\"doc-footnote\"><p>Note.</p></aside>"
        )
    };
    // At the limit the id is the label.
    let at = "n".repeat(rezzer_html::MAX_LABEL_BYTES);
    assert_eq!(note_refs(&read(&page(&at)).blocks), [at]);
    // One byte more: a made label.
    let over = "n".repeat(rezzer_html::MAX_LABEL_BYTES + 1);
    assert_eq!(note_refs(&read(&page(&over)).blocks), ["note-1"]);
}

#[test]
fn a_reference_is_only_a_marker_up_to_the_character_limit() {
    assert_eq!(rezzer_html::MAX_MARKER_CHARS, 8);
    let page = |marker: &str| {
        format!(
            "<p>As in <a href=\"#k\" role=\"doc-noteref\">{marker}</a>.</p>\
             <aside id=\"k\" role=\"doc-footnote\"><p>Kant note.</p></aside>"
        )
    };
    // At the limit (brackets off) the marker goes; the footnote reference replaces it.
    let at = format!("[{}]", "7".repeat(rezzer_html::MAX_MARKER_CHARS));
    let md = markdown(&read(&page(&at)).blocks);
    assert!(md.contains("As in [^k]."), "{md}");
    // One character more: the text is kept before the reference.
    let over = "7".repeat(rezzer_html::MAX_MARKER_CHARS + 1);
    let md = markdown(&read(&page(&format!("[{over}]"))).blocks);
    assert!(md.contains(&format!("As in \\[{over}\\][^k].")), "{md}");
}

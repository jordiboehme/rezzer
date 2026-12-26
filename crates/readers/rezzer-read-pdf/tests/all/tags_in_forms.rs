// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tagged content inside form XObjects: its numbers are looked up by the `/StructParents` key
//! of the form, or as numbers of the page where the file leaves no doubt.

use crate::common::{Builder, assert_steps_within, counted, markdown, read, read_in};
use rezzer_model::ReadOutcome;

/// A structure element: its role, the element over it, the numbers of its content and more
/// keys. Its page is the first one, unless the keys have a `/Pg`. After a `/K` in the keys stand
/// more entries of its content. `P1`, `P2`, `X0` and `X1` there stand for references to the
/// pages and forms, `C1` and `C2` for the content streams of the pages.
struct Elem(&'static str, Option<usize>, &'static [usize], &'static str);

/// The elements of [`all_kinds`] and what they hold: headings, paragraphs, a list, a table and
/// a figure.
const ELEMS: [Elem; 18] = [
    Elem("H1", None, &[0], ""),
    Elem("P", None, &[1], ""),
    Elem("H2", None, &[2], ""),
    Elem("L", None, &[], ""),
    Elem("LI", Some(3), &[], ""),
    Elem("LBody", Some(4), &[3], ""),
    Elem("LI", Some(3), &[], ""),
    Elem("LBody", Some(6), &[4], ""),
    Elem("Table", None, &[], ""),
    Elem("TR", Some(8), &[], ""),
    Elem("TH", Some(9), &[5], ""),
    Elem("TH", Some(9), &[6], ""),
    Elem("TR", Some(8), &[], ""),
    Elem("TD", Some(12), &[7], ""),
    Elem("TD", Some(12), &[8], ""),
    Elem("Figure", None, &[9], "/Alt (A chart of the lamps.)"),
    Elem("P", None, &[10], ""),
    Elem("P", None, &[11], "/ActualText (The bell rang.)"),
];

/// One line of text in marked content `number`.
fn line(number: usize, x: f32, y: f32, text: &str) -> String {
    format!("/Span <</MCID {number}>> BDC BT /F1 10 Tf {x} {y} Td ({text}) Tj ET EMC\n")
}

/// The content of [`ELEMS`] numbered from `from`: only the parts in `parts`.
fn all_kinds(parts: std::ops::Range<usize>) -> String {
    let texts = [
        (56.0, 780.0, "The old harbour"),
        (
            56.0,
            755.0,
            "The lamp stands in the hall of the old harbour.",
        ),
        (56.0, 730.0, "In the store"),
        (70.0, 705.0, "Ink and quills"),
        (70.0, 691.0, "Lamps and oil"),
        (56.0, 660.0, "Ware"),
        (300.0, 660.0, "Place"),
        (56.0, 640.0, "Wicks"),
        (300.0, 640.0, "Shelf"),
        (0.0, 0.0, ""),
        (56.0, 480.0, "Then the clerk went home."),
        (56.0, 455.0, "Th b rg."),
    ];
    parts
        .map(|k| match texts[k] {
            (_, _, "") => {
                "/Figure <</MCID 9>> BDC q 90 0 0 60 56 520 cm /Im Do Q EMC\n".to_string()
            }
            (x, y, text) => line(k, x, y, text),
        })
        .collect()
}

/// A tagged file with [`ELEMS`]: `pages` and `forms` (`/X0`, `/X1` ..., which every page and
/// form can draw)
/// each with their keys and content, and the rows of the parent tree by their key: the element
/// of each number, by its place in `elems`.
fn file(pages: &[(&str, &str)], forms: &[(&str, &str)], rows: &[(i64, &[usize])]) -> Vec<u8> {
    file_of(&ELEMS, pages, forms, rows)
}

fn file_of(
    elems: &[Elem],
    pages: &[(&str, &str)],
    forms: &[(&str, &str)],
    rows: &[(i64, &[usize])],
) -> Vec<u8> {
    let mut b = Builder::default();
    let (catalog, tree, root) = (b.reserve(), b.reserve(), b.reserve());
    let font = b.add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
    let [picture, other, third] = [120, 30, 200].map(|grey| {
        b.stream(
            "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray \
             /BitsPerComponent 8",
            &[grey; 16],
        )
    });
    let ids: Vec<u32> = forms.iter().map(|_| b.reserve()).collect();
    let names: String = ids
        .iter()
        .enumerate()
        .map(|(k, id)| format!("/X{k} {id} 0 R "))
        .collect();
    let resources = b.add(format!(
        "<< /Font << /F1 {font} 0 R >> /XObject << /Im {picture} 0 R /In {other} 0 R \
         /Jm {third} 0 R {names} >> >>"
    ));
    for (id, (keys, content)) in ids.iter().zip(forms) {
        let len = content.len();
        b.set(
            *id,
            format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 595 842] {keys} \
                 /Resources {resources} 0 R /Length {len} >>\nstream\n{content}\nendstream"
            ),
        );
    }
    let mut contents = Vec::new();
    let kids: Vec<u32> = pages
        .iter()
        .map(|(keys, content)| {
            let content = b.stream("", content.as_bytes());
            contents.push(content);
            b.add(format!(
                "<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 595 842] {keys} \
                 /Resources {resources} 0 R /Contents {content} 0 R >>"
            ))
        })
        .collect();
    let refs = |ids: &[u32]| -> String { ids.iter().map(|r| format!("{r} 0 R ")).collect() };
    b.set(
        tree,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            refs(&kids),
            kids.len()
        ),
    );
    let at: Vec<u32> = elems.iter().map(|_| b.reserve()).collect();
    let below = |up: Option<usize>| -> Vec<u32> {
        let own = |k: &usize| elems[*k].1 == up;
        (0..elems.len()).filter(own).map(|k| at[k]).collect()
    };
    for (k, Elem(role, up, numbers, more)) in elems.iter().enumerate() {
        let up = up.map_or(root, |u| at[u]);
        let numbers: String = numbers.iter().map(|m| format!("{m} ")).collect();
        let mut more = more.to_string();
        for (name, ids) in [("P", &kids), ("C", &contents), ("X", &ids)] {
            for (i, id) in ids.iter().enumerate() {
                let i = if name == "X" { i } else { i + 1 };
                more = more.replace(&format!("{name}{i} "), &format!("{id} 0 R "));
            }
        }
        let (more, entries) = more.split_once("/K").unwrap_or((&more, ""));
        let page = if more.contains("/Pg") {
            String::new()
        } else {
            format!("/Pg {} 0 R", kids[0])
        };
        b.set(
            at[k],
            format!(
                "<< /Type /StructElem /S /{role} /P {up} 0 R {page} {more} \
                 /K [{numbers}{entries}{}] >>",
                refs(&below(Some(k)))
            ),
        );
    }
    let nums: String = rows
        .iter()
        .map(|(key, row)| {
            let row: Vec<u32> = row.iter().map(|e| at[*e]).collect();
            format!("{key} [{}] ", refs(&row))
        })
        .collect();
    b.set(
        root,
        format!(
            "<< /Type /StructTreeRoot /K [{}] /ParentTree << /Nums [{nums}] >> >>",
            refs(&below(None))
        ),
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

/// The element of each number of [`all_kinds`].
const ALL: [usize; 12] = [0, 1, 2, 5, 7, 10, 11, 13, 14, 15, 16, 17];
const PAGE: &str = "/StructParents 0";
const FORM: &str = "/StructParents 5";

/// The text of the file and the captions of its pictures.
fn shape(out: &ReadOutcome) -> (String, Vec<Option<String>>) {
    let captions = out.document.assets.iter().map(|a| a.caption.clone());
    let text = markdown(out);
    let body = text.split_once("\n---\n").map_or(&text[..], |t| t.1);
    (body.to_string(), captions.collect())
}

/// Headings, lists, tables, an ActualText and the alternative text of a figure read inside a
/// form as they do in the content of the page, whether the numbers are the page's or the
/// form's.
#[test]
fn tagged_content_reads_the_same_inside_a_form() {
    let c = all_kinds(0..12);
    let plain = shape(&read(&file(&[(PAGE, &c)], &[], &[(0, &ALL)])));
    for part in [
        "# The old harbour\n",
        "## In the store\n",
        "- Ink and quills\n",
        "| Wicks | Shelf |",
        "The bell rang.",
    ] {
        assert!(plain.0.contains(part), "{part:?} in {}", plain.0);
    }
    assert!(
        plain
            .1
            .iter()
            .flatten()
            .any(|c| c == "A chart of the lamps."),
        "{:?}",
        plain.1
    );
    let draw = "/X0 Do\n";
    let (top, low) = (all_kinds(0..3), all_kinds(3..12));
    let mixed = format!("{top}{draw}");
    let nested = format!("{top}/X1 Do\n");
    let empty: String = (0..12)
        .map(|m| format!("/Span <</MCID {m}>> BDC BT /F1 10 Tf () Tj ET EMC\n"))
        .collect();
    let empty = format!("{empty}{draw}");
    let first = [0, 1, 2];
    type Case<'a> = (
        &'a str,
        (&'a str, &'a str),
        Vec<(&'a str, &'a str)>,
        Vec<(i64, &'a [usize])>,
    );
    let cases: Vec<Case<'_>> = vec![
        ("no key", (PAGE, draw), vec![("", &c)], vec![(0, &ALL)]),
        (
            "the key of the page",
            (PAGE, draw),
            vec![(PAGE, &c)],
            vec![(0, &ALL)],
        ),
        (
            "the key of the page, both show text",
            (PAGE, &mixed),
            vec![(PAGE, &low)],
            vec![(0, &ALL)],
        ),
        (
            "a key of its own",
            ("", draw),
            vec![(FORM, &c)],
            vec![(5, &ALL)],
        ),
        (
            "a key of its own, the page names nothing",
            (PAGE, draw),
            vec![(FORM, &c)],
            vec![(0, &[]), (5, &ALL)],
        ),
        (
            "both keys name the same",
            (PAGE, draw),
            vec![(FORM, &c)],
            vec![(0, &ALL), (5, &ALL)],
        ),
        (
            "a key the parent tree does not know",
            (PAGE, draw),
            vec![(FORM, &c)],
            vec![(0, &ALL)],
        ),
        (
            "a key that names a part",
            (PAGE, draw),
            vec![(FORM, &c)],
            vec![(0, &ALL), (5, &first)],
        ),
        (
            "nothing is shown under the numbers of the page",
            (PAGE, &empty),
            vec![("", &c)],
            vec![(0, &ALL)],
        ),
        (
            "a form in a form, no key",
            (PAGE, draw),
            vec![("", &nested), ("", &low)],
            vec![(0, &ALL)],
        ),
        (
            "a form without a key in one with a key",
            (PAGE, draw),
            vec![(FORM, &nested), ("", &low)],
            vec![(0, &[]), (5, &ALL)],
        ),
        (
            "a form with a key in one with a key",
            (PAGE, draw),
            vec![(FORM, &nested), ("/StructParents 6", &low)],
            vec![(0, &[]), (5, &first), (6, &ALL)],
        ),
        (
            "a form with a key in one without",
            (PAGE, draw),
            vec![("", &nested), (FORM, &low)],
            vec![(0, &first), (5, &ALL)],
        ),
        (
            "a form with the key of the page in one with a key",
            (PAGE, draw),
            vec![(FORM, &nested), (PAGE, &low)],
            vec![(0, &ALL), (5, &first)],
        ),
    ];
    for (name, page, forms, rows) in cases {
        let out = shape(&read(&file(&[page], &forms, &rows)));
        assert_eq!(out, plain, "{name}");
    }
}

const TWO: [Elem; 4] = [
    Elem("H1", None, &[0], ""),
    Elem("H2", None, &[1], ""),
    Elem("H3", None, &[2], ""),
    Elem("P", None, &[3], ""),
];

/// The heading level the tags give the line `text`, 0 for none. The headings of a page stand
/// one level under the title of the document.
fn level(t: &str, text: &str) -> usize {
    let l = t.lines().find(|l| l.contains(text));
    let l = l.unwrap_or_else(|| panic!("{text:?} in {t}"));
    l.chars()
        .take_while(|c| *c == '#')
        .count()
        .saturating_sub(1)
}

/// A number that the page and a form both show, or two forms, names nothing in a form without
/// a key: the page keeps its own, two forms leave a doubt. A form drawn twice is one content.
/// With a key of its own the form's text takes the form's element, never the page's.
#[test]
fn a_number_that_two_contents_show_names_only_the_one_with_the_key() {
    let head = line(0, 56.0, 780.0, "The old harbour");
    let text = |m: usize, y: f32| line(m, 56.0, y, "The lamp stands in the hall.");
    let other = line(1, 56.0, 600.0, "The bell of the tower");
    let twice = "/X0 Do q 1 0 0 1 0 -300 cm /X0 Do Q\n";
    let t = |page: &str, forms: &[(&str, &str)], rows: &[(i64, &[usize])]| {
        let page = format!("{head}{page}");
        let t = markdown(&read(&file_of(&TWO, &[(PAGE, &page)], forms, rows)));
        assert_eq!(level(&t, "The old harbour"), 1, "{t}");
        t
    };
    let rows: &[(i64, &[usize])] = &[(0, &[0, 1]), (5, &[2])];
    let lamp = "The lamp stands";
    assert_eq!(
        level(&t("/X0 Do\n", &[("", &text(0, 700.0))], rows), lamp),
        0
    );
    assert_eq!(
        level(&t("/X0 Do\n", &[("", &text(1, 700.0))], rows), lamp),
        2
    );
    // A line between the two: one heading does not go on in the other.
    let between = "BT /F1 10 Tf 56 550 Td (Then the clerk went home.) Tj ET\n";
    let out = t(&format!("{between}{twice}"), &[("", &text(1, 700.0))], rows);
    let heads = out
        .lines()
        .filter(|l| *l == "### The lamp stands in the hall.");
    assert_eq!(heads.count(), 2, "{out}");
    let out = t(
        "/X0 Do /X1 Do\n",
        &[("", &text(1, 700.0)), ("", &other)],
        rows,
    );
    assert_eq!((level(&out, lamp), level(&out, "The bell")), (0, 0));
    // A picture under number 1 of the page leaves the same doubt as text.
    let picture = "/H2 <</MCID 1>> BDC q 60 0 0 40 56 500 cm /Im Do Q EMC\n/X0 Do\n";
    assert_eq!(level(&t(picture, &[("", &text(1, 700.0))], rows), lamp), 0);
    // A sequence that its form does not close ends with the form: it holds no text after it.
    let open = "/X0 Do BT /F1 10 Tf 56 550 Td (Then the clerk went home.) Tj ET /X1 Do\n";
    let unclosed = "/Span <</MCID 1>> BDC\n";
    let out = t(open, &[("", unclosed), ("", &text(1, 700.0))], rows);
    assert_eq!(level(&out, lamp), 2);
    // The page shows number 0; the parent tree does not know the key of the form.
    let stale: &[(i64, &[usize])] = &[(0, &[0, 1])];
    let form = (FORM, &text(0, 700.0)[..]);
    assert_eq!(level(&t("/X0 Do\n", &[form], stale), lamp), 0);
    // With a row of its own the same number names the third heading.
    assert_eq!(level(&t("/X0 Do\n", &[form], rows), lamp), 3);
    // So it does beside a number 2 of the page, a paragraph.
    let rows: &[(i64, &[usize])] = &[(0, &[0, 1, 3]), (5, &[2, 2, 2])];
    let page = format!("{}/X0 Do\n", line(2, 56.0, 650.0, "The bell of the tower"));
    let out = t(&page, &[(FORM, &text(2, 700.0))], rows);
    assert_eq!((level(&out, lamp), level(&out, "The bell")), (3, 0));
}

/// The number that a form without a key shares with what it is drawn in names nothing in the
/// form, and still names the element of the form or page around it. A form with the key of the
/// page means the elements of the page, also where both show the number.
#[test]
fn a_number_in_a_form_without_a_key_gives_way_to_the_content_around_it() {
    let bell = line(1, 56.0, 700.0, "The bell of the tower");
    let lamp = line(1, 56.0, 650.0, "The lamp stands in the hall.");
    let head = line(0, 56.0, 780.0, "The old harbour");
    let draw = |k: usize| format!("/X{k} Do\n");
    let with = |text: &str, k: usize| format!("{text}{}", draw(k));
    let rows: &[(i64, &[usize])] = &[(0, &[0, 1]), (5, &[0, 2])];
    for (name, page, forms, bell_level, lamp_level) in [
        (
            "in a form with a key",
            draw(0),
            vec![(FORM, with(&bell, 1)), ("", lamp.clone())],
            3,
            0,
        ),
        (
            "in a form with the key of the page",
            with(&bell, 0),
            vec![(PAGE, draw(1)), ("", lamp.clone())],
            2,
            0,
        ),
        (
            "the key of the page",
            with(&bell, 0),
            vec![(PAGE, lamp.clone())],
            2,
            2,
        ),
    ] {
        let forms: Vec<(&str, &str)> = forms.iter().map(|(k, c)| (*k, &c[..])).collect();
        let t = markdown(&read(&file_of(
            &TWO,
            &[(PAGE, &format!("{head}{page}"))],
            &forms,
            rows,
        )));
        let got = (level(&t, "The bell"), level(&t, "The lamp"));
        assert_eq!(got, (bell_level, lamp_level), "{name}: {t}");
    }
}

/// A form with a key on two pages: its elements are of the first page, and the table it holds
/// is not filled a second time.
#[test]
fn a_form_on_two_pages_gives_its_elements_to_their_page() {
    let c = all_kinds(0..9);
    let nine = &ALL[..9];
    for (form, rows) in [
        (FORM, vec![(0, &[][..]), (1, &[][..]), (5, nine)]),
        ("", vec![(0, nine), (1, &[][..])]),
    ] {
        let pages = [(PAGE, "/X0 Do\n"), ("/StructParents 1", "/X0 Do\n")];
        let t = markdown(&read(&file(&pages, &[(form, &c)], &rows)));
        assert_eq!(level(&t, "The old harbour"), 1, "{t}");
        assert!(t.contains("| Wicks | Shelf |"), "{t}");
        assert!(!t.contains("Wicks Wicks"), "{t}");
        assert_eq!(t.matches("Wicks").count(), 2, "{t}");
    }
}

/// The same text drawn by a form and by the page at one place is read once, by the copy that
/// the tags name, whichever is drawn first.
#[test]
fn of_text_drawn_twice_the_copy_with_an_element_stays() {
    let c = all_kinds(0..9);
    let nine = &ALL[..9];
    let plain = shape(&read(&file(&[(PAGE, &c)], &[], &[(0, nine)])));
    let one = line(0, 56.0, 780.0, "The old harbour");
    let single = shape(&read(&file(&[(PAGE, &one)], &[], &[(0, &[0])])));
    assert!(single.0.contains("# The old harbour"), "{}", single.0);
    for (c, want) in [(&c, &plain), (&one, &single)] {
        for page in [format!("/X0 Do\n{c}"), format!("{c}/X0 Do\n")] {
            let out = shape(&read(&file(&[(PAGE, &page)], &[("", c)], &[(0, nine)])));
            assert_eq!(&out, want, "{page}");
        }
    }
    // Both on the page, one after the other; and a part of the text drawn again, which the
    // tags name: the whole stays.
    let bare = |text: &str| format!("BT /F1 10 Tf 56 780 Td ({text}) Tj ET\n");
    let page = format!("{}{one}", bare("The old harbour"));
    let out = shape(&read(&file(&[(PAGE, &page)], &[], &[(0, nine)])));
    assert_eq!(out, single);
    let part = line(0, 56.0, 780.0, "The old");
    let page = format!("{}{part}", bare("The old harbour"));
    let t = markdown(&read(&file(&[(PAGE, &page)], &[], &[(0, nine)])));
    assert!(t.contains("The old harbour"), "{t}");
}

/// Number 0 of the page is a paragraph and number 0 of a form a figure: the picture in the
/// paragraph does not get the figure's alternative text, the one in the form does.
#[test]
fn a_figure_in_a_form_leaves_the_picture_of_the_page_alone() {
    const PARTS: [Elem; 2] = [
        Elem("P", None, &[0], ""),
        Elem("Figure", None, &[0], "/Alt (A chart of the lamps.)"),
    ];
    let picture = |name: &str, x: u32| {
        format!("/Span <</MCID 0>> BDC q 60 0 0 40 {x} 400 cm /{name} Do Q EMC\n")
    };
    let rows: &[(i64, &[usize])] = &[(0, &[0]), (5, &[1])];
    let page = format!(
        "BT /F1 12 Tf 72 700 Td (Lamps.) Tj ET\n{}/X0 Do\n",
        picture("In", 56)
    );
    let form = picture("Im", 300);
    let out = read(&file_of(&PARTS, &[(PAGE, &page)], &[(FORM, &form)], rows));
    assert_eq!(caption(&out, "box 56, 400"), None);
    assert_eq!(caption(&out, "box 300, 400"), Some("A chart of the lamps."));
}

/// The caption of the picture whose box starts at `place`.
fn caption<'a>(out: &'a ReadOutcome, place: &str) -> Option<&'a str> {
    let of = |a: &&rezzer_model::Asset| a.alt.as_deref().is_some_and(|t| t.contains(place));
    let asset = out.document.assets.iter().find(of);
    let asset = asset.unwrap_or_else(|| panic!("{place}: {:?}", out.document.assets));
    asset.caption.as_deref()
}

/// Marked content `number` with a picture whose box starts at `x`, 400.
fn drawn(number: usize, name: &str, x: u32) -> String {
    format!("/Span <</MCID {number}>> BDC q 60 0 0 40 {x} 400 cm /{name} Do Q EMC\n")
}

const LAMPS: &str = "BT /F1 12 Tf 72 700 Td (Lamps.) Tj ET\n";

/// A parent tree that gives the number of a picture to the element around its Figure, or to
/// the wrong Figure, takes no alternative text away: the Figure lists the number itself, and no
/// form is there that could hold it.
#[test]
fn a_figure_keeps_its_picture_when_the_parent_tree_names_another_element() {
    const PARTS: [Elem; 3] = [
        Elem("Sect", None, &[], ""),
        Elem("Figure", Some(0), &[1], "/Alt (The bell)"),
        Elem("Figure", Some(0), &[0], "/Alt (The lamp)"),
    ];
    let page = format!("{LAMPS}{}{}", drawn(0, "Im", 56), drawn(1, "In", 300));
    for row in [[2, 1], [0, 0], [1, 2]] {
        let out = read(&file_of(&PARTS, &[(PAGE, &page)], &[], &[(0, &row)]));
        assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"), "{row:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{row:?}");
        assert!(!markdown(&out).contains("not matched"), "{row:?}");
    }
    // The bell stands in a form: its reference says so, and the parent tree gives the number
    // 0 of the page to the section around the lamp only.
    const IN_FORM: [Elem; 3] = [
        Elem("Sect", None, &[], ""),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The bell) /K <</Type /MCR /Stm X0 /MCID 0>>",
        ),
        Elem("Figure", Some(0), &[0], "/Alt (The lamp)"),
    ];
    let page = format!("{LAMPS}{}/X0 Do\n", drawn(0, "Im", 56));
    let form = drawn(0, "In", 300);
    for row in [[2], [0]] {
        let rows: &[(i64, &[usize])] = &[(0, &row), (5, &[1])];
        let out = read(&file_of(&IN_FORM, &[(PAGE, &page)], &[(FORM, &form)], rows));
        assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"), "{row:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{row:?}");
    }
    // Both stand in the form, and its row of the parent tree is wrong.
    const BOTH: [Elem; 3] = [
        Elem("Sect", None, &[], ""),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The bell) /K <</Type /MCR /Stm X0 /MCID 1>>",
        ),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The lamp) /K <</Type /MCR /Stm X0 /MCID 0>>",
        ),
    ];
    let both = format!("{}{}", drawn(0, "Im", 56), drawn(1, "In", 300));
    let page_draws = format!("{LAMPS}/X0 Do\n");
    for row in [[2, 1], [0, 0], [1, 2]] {
        let pages = [(PAGE, &page_draws[..])];
        let out = read(&file_of(&BOTH, &pages, &[(FORM, &both)], &[(5, &row)]));
        assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"), "{row:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{row:?}");
    }
    // The form of the bell is not drawn: its number does not take a picture of the page.
    const HIDDEN: [Elem; 2] = [
        Elem("P", None, &[0, 1], ""),
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The bell) /K <</Type /MCR /Stm X0 /MCID 0>>",
        ),
    ];
    let undrawn = format!("{LAMPS}{both}");
    let rows: &[(i64, &[usize])] = &[(0, &[0, 0]), (5, &[1])];
    let pages = [(PAGE, &undrawn[..])];
    let out = read(&file_of(&HIDDEN, &pages, &[(FORM, &form)], rows));
    assert_eq!(caption(&out, "box 56, 400"), None);
    assert_eq!(caption(&out, "box 300, 400"), None);
    // The same without the reference to the form: the page gives its number 0 to a paragraph
    // around the lamp, which does not list it. The number stays with the Figures that do.
    const PLAIN: [Elem; 3] = [
        Elem("P", None, &[], ""),
        Elem("Figure", Some(0), &[0], "/Alt (The lamp)"),
        Elem("P", None, &[1], ""),
    ];
    let page = format!("{LAMPS}{}/X0 Do\n", drawn(0, "Im", 56));
    let rows: &[(i64, &[usize])] = &[(0, &[0]), (5, &[1])];
    let out = read(&file_of(&PLAIN, &[(PAGE, &page)], &[(FORM, &form)], rows));
    assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"));
}

/// The page of a reference wins over the page of its element: a Figure of the first page with
/// its picture on the second one, and one with pictures on both.
#[test]
fn a_figure_stands_on_the_pages_of_its_references() {
    let second = "/StructParents 1";
    let first = format!("{LAMPS}{}", drawn(0, "Im", 56));
    let bare = LAMPS.to_string();
    let next = drawn(0, "In", 300);
    let bell = |more: &'static str, own: &'static [usize]| {
        [
            Elem("Figure", None, own, more),
            Elem("Figure", None, &[], "/Alt (The clock) /Pg P2 /K 1"),
        ]
    };
    let clock = drawn(1, "Jm", 100);
    let on_page = "/Alt (The bell) /K <</Type /MCR /Pg P2 /MCID 0>>";
    let in_form = "/Alt (The bell) /K <</Type /MCR /Pg P2 /Stm X0 /MCID 0>>";
    for (more, key, content) in [
        (on_page, "", format!("{next}{clock}")),
        (in_form, FORM, format!("{clock}/X0 Do\n")),
        // A form without a key: its number is one of the page.
        (in_form, "", format!("{clock}/X0 Do\n")),
    ] {
        let content = format!("{LAMPS}{content}");
        let rows: &[(i64, &[usize])] = &[(0, &[0]), (1, &[0, 1]), (5, &[0])];
        for (own, page) in [(&[][..], &bare), (&[0][..], &first)] {
            let pages = [(PAGE, &page[..]), (second, &content[..])];
            let out = read(&file_of(&bell(more, own), &pages, &[(key, &next)], rows));
            assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{more}");
            assert_eq!(caption(&out, "box 100, 400"), Some("The clock"), "{more}");
            if !own.is_empty() {
                assert_eq!(caption(&out, "box 56, 400"), Some("The bell"), "{more}");
            }
            assert!(!markdown(&out).contains("not matched"), "{more}");
        }
    }
    // The second page shows nothing of the Figure: its text is said once, on its own page, and
    // a picture without a tag there does not take it.
    let pages = [(PAGE, &bare[..]), (second, &drawn(7, "In", 300)[..])];
    let out = read(&file_of(&bell(on_page, &[0]), &pages, &[], &[(0, &[0])]));
    let t = markdown(&out);
    assert_eq!(t.matches("The bell").count(), 1, "{t}");
    assert_eq!(caption(&out, "box 300, 400"), Some("The clock"));
    // With no other Figure for it, that picture stays without a caption.
    let alone = [Elem("Figure", None, &[0], on_page)];
    let out = read(&file_of(&alone, &pages, &[], &[(0, &[0])]));
    assert_eq!(caption(&out, "box 300, 400"), None);
    // So it is on a page without a picture, and on one that is shown whole: its own Figure
    // comes first there, and the one of the first page is not said again.
    let whole = "q 595 0 0 842 0 0 cm /In Do Q\n";
    for content in [LAMPS, whole] {
        let pages = [(PAGE, &bare[..]), (second, content)];
        let out = read(&file_of(&bell(on_page, &[0]), &pages, &[], &[(0, &[0])]));
        let t = markdown(&out);
        assert_eq!(t.matches("The bell").count(), 1, "{t}");
        assert!(t.contains("The clock"), "{t}");
    }
}

/// The rows of a table: the cells of page 1, then four of page 2, placed by their references.
macro_rules! long_table {
    ($entry:literal) => {
        [
            Elem("H1", None, &[4], ""),
            Elem("Table", None, &[], ""),
            Elem("TR", Some(1), &[], "/Pg null"),
            Elem("TH", Some(2), &[0], "/Pg null"),
            Elem("TH", Some(2), &[1], "/Pg null"),
            Elem("TR", Some(1), &[], "/Pg null"),
            Elem("TD", Some(5), &[], concat!("/Pg null /K ", $entry, "0>>")),
            Elem("TD", Some(5), &[], concat!("/Pg null /K ", $entry, "1>>")),
            Elem("TR", Some(1), &[], "/Pg null"),
            Elem("TD", Some(8), &[], concat!("/Pg null /K ", $entry, "2>>")),
            Elem("TD", Some(8), &[], concat!("/Pg null /K ", $entry, "3>>")),
            Elem("TR", Some(1), &[], "/Pg null"),
            Elem("TD", Some(11), &[], concat!("/Pg null /K ", $entry, "4>>")),
            Elem("TD", Some(11), &[], concat!("/Pg null /K ", $entry, "5>>")),
            Elem("P", None, &[5], concat!("/K ", $entry, "6>>")),
            Elem("H2", None, &[], concat!("/K ", $entry, "7>>")),
        ]
    };
}
const ON_PAGE: [Elem; 16] = long_table!("<</Type /MCR /Pg P2 /MCID ");
const IN_X0: [Elem; 16] = long_table!("<</Type /MCR /Pg P2 /Stm X0 /MCID ");

/// Content of an element that begins on an earlier page, or whose section only has a page:
/// the references say where it stands, and the key of a form is taken there and only there.
/// The cells on the second page are none of the first one, whose few cells stay a table.
#[test]
fn content_in_a_form_belongs_to_the_page_of_its_reference() {
    let first: String = [
        line(4, 56.0, 780.0, "The old harbour"),
        line(0, 56.0, 740.0, "Ware"),
        line(1, 300.0, 740.0, "Place"),
        line(5, 56.0, 100.0, "The clerk took the lamp"),
    ]
    .concat();
    let cells = |shown: &[usize]| -> String {
        let names = ["Ink", "Cellar", "Quills", "Drawer", "Oil", "Shelf"];
        let cell = |(k, name): (usize, &&str)| {
            let name = if shown.contains(&k) { name } else { "" };
            let (x, y) = (56.0 + 244.0 * (k % 2) as f32, 780.0 - 16.0 * (k / 2) as f32);
            line(k, x, y, name)
        };
        names.iter().enumerate().map(cell).collect()
    };
    let more = [
        line(6, 56.0, 700.0, "and went home in the evening with the oil."),
        line(7, 56.0, 660.0, "In the store"),
    ]
    .concat();
    let own: &[usize] = &[3, 4, 3, 3, 0, 14];
    let next: &[usize] = &[6, 7, 9, 10, 12, 13, 14, 15];
    let second = "/StructParents 1";
    let content = format!("{}{more}", cells(&[0, 1, 2, 3, 4, 5]));
    let pages = [(PAGE, &first[..]), (second, &content[..])];
    let plain = shape(&read(&file_of(
        &ON_PAGE,
        &pages,
        &[],
        &[(0, own), (1, next)],
    )));
    for part in [
        "# The old harbour\n",
        "| Ware | Place |",
        "| Oil | Shelf |",
        "## In the store\n",
    ] {
        assert!(plain.0.contains(part), "{part:?} in {}", plain.0);
    }
    for (draw, rows) in [
        ("/X0 Do\n", vec![(0, own), (1, &[][..]), (5, next)]),
        // The first page names other elements for the numbers.
        ("/X0 Do\n", vec![(0, own), (1, own), (5, next)]),
    ] {
        let pages = [(PAGE, &first[..]), (second, draw)];
        let out = shape(&read(&file_of(&IN_X0, &pages, &[(FORM, &content)], &rows)));
        assert_eq!(out, plain);
    }
    // The same form on the first page too: there it is no part of the elements.
    let both = format!("{first}q 1 0 0 1 0 -200 cm /X0 Do Q\n");
    let pages = [(PAGE, &both[..]), (second, "/X0 Do\n")];
    let rows: &[(i64, &[usize])] = &[(0, own), (5, next)];
    let t = markdown(&read(&file_of(&IN_X0, &pages, &[(FORM, &content)], rows)));
    assert_eq!(t.matches("| Oil | Shelf |").count(), 1, "{t}");
    assert_eq!(t.matches("## In the store\n").count(), 1, "{t}");
    assert!(!t.contains("Ink Ink"), "{t}");
    // Few of the cells on the second page have a text: their columns stay.
    let content = format!("{}{more}", cells(&[0, 3]));
    let pages = [(PAGE, &first[..]), (second, &content[..])];
    let t = markdown(&read(&file_of(
        &ON_PAGE,
        &pages,
        &[],
        &[(0, own), (1, next)],
    )));
    assert!(
        t.contains("| Ink |  |") && t.contains("|  | Drawer |"),
        "{t}"
    );
}

/// Two forms with one key that both show a number: the file does not say which one the element
/// means, so neither is it. One form drawn twice is one content, and a form that shows nothing
/// under the number takes nothing away.
#[test]
fn two_forms_with_one_key_leave_the_element_open() {
    let lamp = line(0, 56.0, 700.0, "The lamp stands in the hall.");
    let bell = line(0, 56.0, 600.0, "The bell of the tower");
    let last = line(1, 56.0, 500.0, "The clerk went home");
    let empty = "/Span <</MCID 0>> BDC EMC\n";
    let rows: &[(i64, &[usize])] = &[(0, &[]), (5, &[0, 1])];
    let t = |page: &str, forms: &[&str]| {
        let forms: Vec<(&str, &str)> = forms.iter().map(|f| (FORM, *f)).collect();
        markdown(&read(&file_of(&TWO, &[(PAGE, page)], &forms, rows)))
    };
    let (both, beside) = ("/X0 Do /X1 Do\n", format!("{bell}{last}"));
    let out = t(both, &[&lamp, &beside]);
    assert_eq!((level(&out, "The lamp"), level(&out, "The bell")), (0, 0));
    // The number that only one of them shows is not in doubt.
    assert!(level(&out, "The clerk") > 0, "{out}");
    let out = t(both, &[&lamp, empty]);
    assert_eq!(level(&out, "The lamp"), 1);
    let out = t("/X0 Do q 1 0 0 1 0 -300 cm /X0 Do Q\n", &[&lamp]);
    assert_eq!(level(&out, "The lamp"), 1);
    // A form without a key in one of them shows the number too: the one with the key is meant.
    let forms = [(FORM, &format!("{lamp}/X1 Do\n")[..]), ("", &bell[..])];
    let out = markdown(&read(&file_of(&TWO, &[(PAGE, "/X0 Do\n")], &forms, rows)));
    assert_eq!((level(&out, "The lamp"), level(&out, "The bell")), (1, 0));
}

/// A form without a key whose number the page or another form shows too: a reference that names
/// the form settles whose content it is. Two references that name it for two elements do not.
#[test]
fn a_reference_that_names_the_form_settles_a_doubt() {
    const NAMED: [Elem; 4] = [
        Elem("H1", None, &[0], ""),
        Elem("H2", None, &[], "/K <</Type /MCR /Stm X0 /MCID 0>>"),
        Elem("H3", None, &[], "/K <</Type /MCR /Pg P1 /Stm X1 /MCID 0>>"),
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The clock) /K <</Type /MCR /Stm X1 /MCID 1>>",
        ),
    ];
    const TWICE: [Elem; 3] = [
        Elem("H1", None, &[0], ""),
        Elem("H2", None, &[], "/K <</Type /MCR /Stm X0 /MCID 0>>"),
        Elem("H3", None, &[], "/K <</Type /MCR /Stm X0 /MCID 0>>"),
    ];
    let head = line(0, 56.0, 780.0, "The old harbour");
    let lamp = line(0, 56.0, 700.0, "The lamp stands in the hall.");
    let more = format!(
        "{}{}",
        line(0, 56.0, 600.0, "The bell of the tower"),
        drawn(1, "Im", 300)
    );
    let page = format!("{head}{}/X0 Do /X1 Do\n", drawn(1, "In", 56));
    let forms = [("", &lamp[..]), ("/StructParents 77", &more[..])];
    let out = read(&file_of(&NAMED, &[(PAGE, &page)], &forms, &[(0, &[0])]));
    let t = markdown(&out);
    let levels = ["The old", "The lamp", "The bell"].map(|text| level(&t, text));
    assert_eq!(levels, [1, 2, 3], "{t}");
    assert_eq!(caption(&out, "box 300, 400"), Some("The clock"));
    assert_eq!(caption(&out, "box 56, 400"), None);
    // Content that a reference names leaves no doubt about the other form, which holds the
    // numbers of the page.
    let of_page = line(0, 56.0, 600.0, "The bell of the tower");
    let forms_too = [("", &lamp[..]), ("", &of_page[..])];
    const ONE: [Elem; 2] = [
        Elem("H1", None, &[0], ""),
        Elem("H2", None, &[], "/K <</Type /MCR /Stm X0 /MCID 0>>"),
    ];
    let pages = [(PAGE, "/X0 Do /X1 Do\n")];
    let t = markdown(&read(&file_of(&ONE, &pages, &forms_too, &[(0, &[0])])));
    assert_eq!(
        (level(&t, "The bell"), level(&t, "The lamp")),
        (1, 2),
        "{t}"
    );
    // The same number in a form without a key inside one with a key, whose content a reference
    // names: it is still the one of the form around it.
    let outer = format!("{lamp}/X1 Do\n");
    let nested = [(FORM, &outer[..]), ("", &of_page[..])];
    let pages = [(PAGE, "/X0 Do\n")];
    let t = markdown(&read(&file_of(&ONE, &pages, &nested, &[(5, &[1])])));
    assert_eq!(level(&t, "The bell"), 0, "{t}");
    assert!(level(&t, "The lamp") > 0, "{t}");
    // A reference counts on its own page only.
    const LATER: [Elem; 2] = [
        Elem("H1", None, &[0], ""),
        Elem("H2", None, &[], "/K <</Type /MCR /Pg P2 /Stm X0 /MCID 0>>"),
    ];
    let first = format!("{head}/X0 Do\n");
    let pages = [(PAGE, &first[..]), ("/StructParents 1", "/X0 Do\n")];
    let forms_later = [("", &lamp[..])];
    let t = markdown(&read(&file_of(&LATER, &pages, &forms_later, &[(0, &[0])])));
    assert_eq!(t.matches("# The lamp stands").count(), 1, "{t}");
    assert_eq!(t.matches("The lamp stands").count(), 2, "{t}");
    // The page gives the number 1, which it does not show, to a paragraph that lists it: the
    // reference of the Figure still names the picture in the form.
    let pages = [(PAGE, &format!("{head}{LAMPS}/X1 Do\n")[..])];
    const LISTED: [Elem; 3] = [
        Elem("H1", None, &[0], ""),
        Elem("P", None, &[1], ""),
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The clock) /K <</Type /MCR /Stm X1 /MCID 1>>",
        ),
    ];
    let out = read(&file_of(&LISTED, &pages, &forms, &[(0, &[0, 1])]));
    assert_eq!(caption(&out, "box 300, 400"), Some("The clock"));
    let page = format!("{head}/X0 Do\n");
    let forms = [("", &lamp[..])];
    let t = markdown(&read(&file_of(
        &TWICE,
        &[(PAGE, &page)],
        &forms,
        &[(0, &[0])],
    )));
    assert_eq!((level(&t, "The old"), level(&t, "The lamp")), (1, 0), "{t}");
}

/// The parent tree of a hostile file: one that holds itself, and one with far more rows than
/// forms. The text is read, and the numbers of the rows that are read name their elements.
#[test]
fn a_broken_parent_tree_costs_no_text() {
    let c = all_kinds(0..3);
    let bytes = file(&[(PAGE, "/X0 Do\n")], &[(FORM, &c)], &[(5, &ALL[..3])]);
    let s = String::from_utf8_lossy(&bytes);
    let loops = s.replace("/ParentTree <<", "/ParentTree << /Kids [3 0 R 3 0 R] ");
    // Object 3 is the root of the tag tree, which now is a node of its own parent tree.
    let loops = loops.replace(
        "/Type /StructTreeRoot",
        "/Type /StructTreeRoot /Kids [3 0 R]",
    );
    let t = markdown(&read(loops.as_bytes()));
    assert!(t.contains("The old harbour"), "{t}");
    let rows: Vec<(i64, &[usize])> = (5..20_000).map(|k| (k, &ALL[..3])).collect();
    let t = markdown(&read(&file(&[(PAGE, "/X0 Do\n")], &[(FORM, &c)], &rows)));
    assert_eq!(level(&t, "The old harbour"), 1, "{t}");
}

/// Forms in forms, each with a key that names nothing: each sequence asks every key over it,
/// and that is charged. Many forms side by side cost what they hold.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn the_lookups_by_the_keys_of_forms_are_counted() {
    let sequences: String = (0..4_000)
        .map(|m| format!("/P <</MCID {m}>> BDC EMC\n"))
        .collect();
    let nested = |deep: usize| {
        let forms: Vec<(String, String)> = (0..deep)
            .map(|k| {
                let content = if k + 1 < deep {
                    format!("/X{} Do\n", k + 1)
                } else {
                    format!("{sequences}{}", line(0, 56.0, 700.0, "The lamp"))
                };
                (format!("/StructParents {}", 100 + k), content)
            })
            .collect();
        let forms: Vec<(&str, &str)> = forms.iter().map(|(k, c)| (&k[..], &c[..])).collect();
        file_of(&TWO, &[(PAGE, "/X0 Do\n")], &forms, &[(0, &[0])])
    };
    let steps = |bytes: &[u8]| {
        let (out, steps) = counted(|| read(bytes));
        assert!(markdown(&out).contains("The lamp"));
        steps
    };
    // Past the bound of the page the fallback parser reads it, without the tags, and that is
    // said.
    let few = rezzer_limits::Limits {
        max_elements: 100_000,
        ..Default::default()
    };
    for (deep, whole) in [(1, true), (40, false)] {
        let budget = rezzer_limits::Budget::new(few.clone());
        let out = read_in(&nested(deep), &Default::default(), &budget);
        let t = markdown(&out);
        assert!(t.contains("The lamp"), "{t}");
        assert_eq!(!t.contains("fallback parser"), whole, "{t}");
    }
    let (one, deep) = (steps(&nested(1)), steps(&nested(40)));
    if let (Some(one), Some(deep)) = (one, deep) {
        // 39 more keys for each of the 4,001 sequences, and little else.
        let more = deep.saturating_sub(one);
        assert!((156_039..180_000).contains(&more), "{one} {deep}");
    }
    // One element with all the content of a keyed form on the second page, asked for each
    // number: its list is read once.
    let long = |n: usize| {
        let list: String = (0..n)
            .map(|m| format!("<</Type /MCR /Pg P2 /Stm X0 /MCID {m}>> "))
            .collect();
        let list: &'static str = Box::leak(format!("/K {list}").into_boxed_str());
        let elems = [Elem("P", None, &[], list)];
        let form: String = (0..n)
            .map(|m| format!("/P <</MCID {m}>> BDC EMC\n"))
            .collect();
        let form = format!("{form}{}", line(0, 56.0, 700.0, "The lamp"));
        let row = vec![0; n];
        let pages = [(PAGE, LAMPS), ("/StructParents 1", "/X0 Do\n")];
        steps(&file_of(&elems, &pages, &[(FORM, &form)], &[(5, &row)]))
    };
    let (half, all) = (long(2_000), long(4_000));
    assert_steps_within("4,000 numbers against 2,000", all, half, 3, 10_000);
    let beside = |n: usize| {
        let forms: Vec<(String, String)> = (0..n)
            .map(|k| {
                let y = 800.0 - 0.7 * k as f32;
                (
                    format!("/StructParents {}", 100 + k),
                    line(0, 56.0, y, "ink"),
                )
            })
            .collect();
        let forms: Vec<(&str, &str)> = forms.iter().map(|(k, c)| (&k[..], &c[..])).collect();
        let draws: String = (0..n).map(|k| format!("/X{k} Do\n")).collect();
        let rows: Vec<(i64, &[usize])> = (0..n).map(|k| (100 + k as i64, &[3][..])).collect();
        let bytes = file_of(&TWO, &[(PAGE, &draws)], &forms, &rows);
        counted(|| read(&bytes)).1
    };
    let (half, all) = (beside(500), beside(1_000));
    assert_steps_within("1,000 forms against 500", all, half, 3, 10_000);
}

/// `/Stm` of a reference can name the content stream of the page itself: such a number is one
/// of the page, not of a form.
#[test]
fn a_reference_to_the_stream_of_the_page_names_no_form() {
    // The section around the Figures lists their numbers too, and has them in the parent tree.
    const PARTS: [Elem; 3] = [
        Elem("Sect", None, &[0, 1], ""),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The bell) /K <</Type /MCR /Stm C1 /MCID 1>>",
        ),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The lamp) /K <</Type /MCR /Stm C1 /MCID 0>>",
        ),
    ];
    let page = format!("{LAMPS}{}{}", drawn(0, "Im", 56), drawn(1, "In", 300));
    for row in [[0, 0], [2, 1], [1, 2]] {
        let out = read(&file_of(&PARTS, &[(PAGE, &page)], &[], &[(0, &row)]));
        assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"), "{row:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{row:?}");
    }
}

/// A reference that names another page than its element, while only the parent tree of the
/// element's page gives the number to the Figure: the page of the reference is wrong.
#[test]
fn a_reference_to_a_wrong_page_leaves_the_figure_on_its_own() {
    let second = "/StructParents 1";
    let shown = format!("{LAMPS}{}{}", drawn(0, "Im", 56), drawn(1, "In", 300));
    let pages = [(PAGE, &shown[..]), (second, LAMPS)];
    const WRONG: [Elem; 4] = [
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The lamp) /K <</Type /MCR /Pg P2 /MCID 0>>",
        ),
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The bell) /K <</Type /MCR /Pg P2 /MCID 1>>",
        ),
        Elem("Sect", None, &[], ""),
        Elem(
            "P",
            None,
            &[],
            "/K <</Type /MCR /Pg P2 /MCID 0>> <</Type /MCR /Pg P2 /MCID 1>>",
        ),
    ];
    // The second page names nothing for the numbers, a section that does not list them, or a
    // paragraph that has them there.
    for next in [&[][..], &[2, 2], &[3, 3]] {
        let rows: &[(i64, &[usize])] = &[(0, &[0, 1]), (1, next)];
        let out = read(&file_of(&WRONG, &pages, &[], rows));
        assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"), "{next:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The bell"), "{next:?}");
        assert!(!markdown(&out).contains("not matched"), "{next:?}");
    }
    // The row of the second page gives the number to the Figure too: the reference is right,
    // and the picture of the first page is none of its.
    const LAMP: [Elem; 1] = [Elem(
        "Figure",
        None,
        &[],
        "/Alt (The lamp) /K <</Type /MCR /Pg P2 /MCID 0>>",
    )];
    let first = format!("{LAMPS}{}", drawn(0, "Im", 56));
    let other = format!("{LAMPS}{}", drawn(0, "In", 300));
    let pages = [(PAGE, &first[..]), (second, &other[..])];
    // So it is when the parent tree gives the number to nobody on both pages.
    for rows in [[(0, &[0][..]), (1, &[0][..])], [(0, &[]), (1, &[])]] {
        let out = read(&file_of(&LAMP, &pages, &[], &rows));
        assert_eq!(caption(&out, "box 56, 400"), None, "{rows:?}");
        assert_eq!(caption(&out, "box 300, 400"), Some("The lamp"), "{rows:?}");
    }
    // Two Figures with one number, each with a reference to the page of the other: what the
    // elements and the parent tree say together stays.
    const CROSSED: [Elem; 2] = [
        Elem(
            "Figure",
            None,
            &[],
            "/Alt (The lamp) /K <</Type /MCR /Pg P2 /MCID 0>>",
        ),
        Elem(
            "Figure",
            None,
            &[],
            "/Pg P2 /Alt (The bell) /K <</Type /MCR /Pg P1 /MCID 0>>",
        ),
    ];
    let out = read(&file_of(&CROSSED, &pages, &[], &[(0, &[0]), (1, &[1])]));
    assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"));
    assert_eq!(caption(&out, "box 300, 400"), Some("The bell"));
    // Both Figures have the page of their section only, and the rows of the parent tree are
    // the wrong way round: it says nothing against the references.
    const SWAPPED: [Elem; 3] = [
        Elem("Sect", None, &[], ""),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Pg null /Alt (The lamp) /K <</Type /MCR /Pg P1 /MCID 0>>",
        ),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Pg null /Alt (The bell) /K <</Type /MCR /Pg P2 /MCID 0>>",
        ),
    ];
    let out = read(&file_of(&SWAPPED, &pages, &[], &[(0, &[2]), (1, &[1])]));
    assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"));
    assert_eq!(caption(&out, "box 300, 400"), Some("The bell"));
    // The bell stands in a form of the second page, where its reference finds it, and the row of
    // the first page is wrong. The paragraph of the second page has the same number there.
    const FOUND: [Elem; 3] = [
        Elem("Sect", None, &[], ""),
        Elem(
            "Figure",
            Some(0),
            &[],
            "/Alt (The bell) /K <</Type /MCR /Pg P2 /Stm X0 /MCID 0>>",
        ),
        Elem("P", Some(0), &[], "/K <</Type /MCR /Pg P2 /MCID 0>>"),
    ];
    let content = format!("{}/X0 Do\n", line(0, 56.0, 700.0, "The clerk went home."));
    let in_form = [(PAGE, LAMPS), (second, &content[..])];
    let form = drawn(0, "In", 300);
    let rows: &[(i64, &[usize])] = &[(0, &[1]), (1, &[2])];
    let out = read(&file_of(&FOUND, &in_form, &[("", &form)], rows));
    assert_eq!(caption(&out, "box 300, 400"), Some("The bell"));
    assert!(!markdown(&out).contains("not matched"));
    // The form is drawn on the first page only: the page of the reference is wrong.
    let content = format!("{LAMPS}/X0 Do\n");
    let in_form = [(PAGE, &content[..]), (second, LAMPS)];
    let out = read(&file_of(&FOUND, &in_form, &[("", &form)], rows));
    assert_eq!(caption(&out, "box 300, 400"), Some("The bell"));
    assert!(!markdown(&out).contains("not matched"));
    // The Figure lists the number for its own page as well: the row of that page is about that
    // entry, and says nothing against the reference.
    const BOTH: [Elem; 1] = [Elem(
        "Figure",
        None,
        &[0],
        "/Alt (The lamp) /K <</Type /MCR /Pg P2 /MCID 0>>",
    )];
    let out = read(&file_of(&BOTH, &pages, &[], &[(0, &[0]), (1, &[])]));
    assert_eq!(caption(&out, "box 56, 400"), Some("The lamp"));
    assert_eq!(caption(&out, "box 300, 400"), Some("The lamp"));
}

/// The parts of the page of [`tied`]: over and under a frame, left and right.
const TIED: [(f32, f32, [&str; 3]); 4] = [
    (
        56.0,
        760.0,
        [
            "The clerk of the hall wrote each",
            "word with great care and read by",
            "the light of the can-",
        ],
    ),
    (
        310.0,
        760.0,
        [
            "Then the bell rang in the tower",
            "and the clerk put the quill and",
            "the paper back on the shelf and",
        ],
    ),
    (
        56.0,
        580.0,
        [
            "dle went on to burn for the hours",
            "that the clerk had left to write",
            "the last page of the register.",
        ],
    ),
    (
        310.0,
        580.0,
        [
            "locked the door of the old hall",
            "before the guard came round to",
            "look at the windows.",
        ],
    ),
];

/// A page of two columns past a frame, whose words leave the order to the tags. Its lines are
/// the numbers from 0 on.
fn tied() -> String {
    let mut c = String::from("q 0.5 w 56 600 484 120 re S Q\n");
    for (part, (x, top, lines)) in TIED.iter().enumerate() {
        for (k, text) in lines.iter().enumerate() {
            c += &line(3 * part + k, *x, top - 12.0 * k as f32, text);
        }
    }
    c
}

/// One element with a long list of content that many pages ask for: each list is read once for
/// the file, not on every page.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "work steps are counted in debug builds only"
)]
fn a_long_list_is_not_read_again_on_each_page() {
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let numbers = |n: usize| -> &'static [usize] { Vec::leak((0..n).collect()) };
    let references = |pages: usize, of: &str, ids: usize| -> String {
        let one = |(p, m)| format!("<</Type /MCR /Pg P{} {of}/MCID {m}>> ", p + 1);
        let all = (0..pages).flat_map(|p| (0..ids).map(move |m| (p, m)));
        all.map(one).collect()
    };
    let keys = |pages: usize| -> Vec<String> {
        (0..pages).map(|k| format!("/StructParents {k}")).collect()
    };
    let file = |elems: &[Elem], content: &str, form: (&str, &str), of_form: bool, pages: usize| {
        let keys = keys(pages);
        let pages: Vec<(&str, &str)> = keys.iter().map(|k| (&k[..], content)).collect();
        let row = [0; 12];
        let mut rows: Vec<(i64, &[usize])> =
            (0..pages.len()).map(|k| (k as i64, &row[..])).collect();
        if of_form {
            rows = vec![(9_000, &row[..])];
        }
        file_of(elems, &pages, &[form], &rows)
    };
    // A Figure on each page whose reference names a form, beside the paragraph.
    let figures = |pages: usize, long: usize| {
        let mut elems = vec![Elem("P", None, numbers(long), "")];
        for k in 1..=pages {
            let more = format!("/Pg P{k} /Alt (The lamp) /K <</Type /MCR /Stm X0 /MCID 0>>");
            elems.push(Elem("Figure", None, &[], leak(more)));
        }
        file(&elems, LAMPS, ("", ""), false, pages)
    };
    // Two columns on each page whose order the tags say.
    let order = |pages: usize, long: usize| {
        let more = leak(format!("/K {}", references(pages, "", 12)));
        let elems = [Elem("P", None, numbers(long), more)];
        file(&elems, &tied(), ("", ""), false, pages)
    };
    // A form with a key on each page.
    let keyed = |pages: usize, long: usize| {
        let more = leak(format!("/K {}", references(pages, "/Stm X0 ", 1)));
        let elems = [Elem("P", None, numbers(long), more)];
        let form = line(0, 56.0, 700.0, "The lamp");
        let form = ("/StructParents 9000", &form[..]);
        file(&elems, "/X0 Do\n", form, true, pages)
    };
    // One Figure with a picture on each page.
    let one_figure = |pages: usize, long: usize| {
        let more = leak(format!("/Alt (The lamp) /K {}", references(pages, "", 1)));
        let elems = [Elem("Figure", None, numbers(long), more)];
        let page = format!("{LAMPS}{}", drawn(0, "Im", 56));
        file(&elems, &page, ("", ""), false, pages)
    };
    // A table that goes on over the pages, a cell for each.
    let table = |pages: usize, long: usize| {
        let more = leak(format!("/K {}", references(pages, "", 1)));
        let elems = [
            Elem("TD", Some(2), numbers(long), more),
            Elem("Table", None, &[], ""),
            Elem("TR", Some(1), &[], ""),
        ];
        let page = line(0, 56.0, 700.0, "The lamp");
        file(&elems, &page, ("", ""), false, pages)
    };
    type Shape<'a> = (&'a str, &'a dyn Fn(usize, usize) -> Vec<u8>);
    let shapes: [Shape<'_>; 5] = [
        ("figures in forms", &figures),
        ("the order of columns", &order),
        ("a form with a key", &keyed),
        ("one figure", &one_figure),
        ("a table", &table),
    ];
    const LONG: usize = 20_000;
    for (name, shape) in shapes {
        let steps = |pages: usize, long: usize| {
            let bytes = shape(pages, long);
            let (out, steps) = counted(|| read(&bytes));
            assert!(markdown(&out).len() > 100, "{name}");
            steps.unwrap_or(0)
        };
        // What ten more pages cost, with a long list and with a short one.
        let more = |long: usize| steps(20, long).saturating_sub(steps(10, long));
        let (short, long) = (more(100), more(LONG));
        eprintln!("{name}: ten more pages take {long} steps, {short} with a short list");
        assert!(long < short + LONG as u64 / 2, "{name}: {long} {short}");
        // The list itself is counted.
        let list = steps(10, LONG).saturating_sub(steps(10, 100));
        assert!(list >= LONG as u64 / 2, "{name}: {list}");
    }
}

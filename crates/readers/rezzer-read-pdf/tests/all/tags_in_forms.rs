// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tagged content inside form XObjects: its numbers are looked up by the `/StructParents` key
//! of the form, or as numbers of the page where the file leaves no doubt.

use crate::common::{Builder, assert_steps_within, counted, markdown, read, read_in};
use rezzer_model::ReadOutcome;

/// A structure element: its role, the element over it, the numbers of its content and more
/// keys. Its page is the first one.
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
    let [picture, other] = [120, 30].map(|grey| {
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
        "<< /Font << /F1 {font} 0 R >> /XObject << /Im {picture} 0 R /In {other} 0 R {names} >> >>"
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
    let kids: Vec<u32> = pages
        .iter()
        .map(|(keys, content)| {
            let content = b.stream("", content.as_bytes());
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
        b.set(
            at[k],
            format!(
                "<< /Type /StructElem /S /{role} /P {up} 0 R /Pg {} 0 R {more} /K [{numbers}{}] >>",
                kids[0],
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
    let caption = |place: &str| {
        let of = |a: &&rezzer_model::Asset| a.alt.as_deref().is_some_and(|t| t.contains(place));
        let asset = out.document.assets.iter().find(of);
        let asset = asset.unwrap_or_else(|| panic!("{place}: {:?}", out.document.assets));
        asset.caption.as_deref()
    };
    assert_eq!(caption("box 56, 400"), None);
    assert_eq!(caption("box 300, 400"), Some("A chart of the lamps."));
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

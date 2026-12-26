// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::path::PathBuf;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use pdfparts::{IssueKind, Limits, McidPlace, Pdf, StructTree};

fn never() -> bool {
    false
}

fn open_bytes(bytes: &[u8]) -> Pdf {
    Pdf::open(bytes, None, &Limits::default(), &never).unwrap()
}

fn corpus(name: &str) -> Pdf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/corpus/pdf")
        .join(name);
    open_bytes(&std::fs::read(path).unwrap())
}

/// The index of the element whose children hold `child`.
fn parent_of(tree: &StructTree, child: usize) -> Option<usize> {
    tree.elems.iter().position(|e| e.children.contains(&child))
}

/// A one-page tagged document. `build` gets the page id and the struct tree root id, adds
/// the elements and returns the root's /K; `root` gets extra entries such as /RoleMap.
fn tagged(build: impl FnOnce(&mut Document, ObjectId, ObjectId) -> (Object, Dictionary)) -> Pdf {
    tagged_on(1, |doc, pages, root| build(doc, pages[0], root))
}

/// The same with `count` pages.
fn tagged_on(
    count: i64,
    build: impl FnOnce(&mut Document, &[ObjectId], ObjectId) -> (Object, Dictionary),
) -> Pdf {
    open_bytes(&tagged_bytes(count, build))
}

fn tagged_bytes(
    count: i64,
    build: impl FnOnce(&mut Document, &[ObjectId], ObjectId) -> (Object, Dictionary),
) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let page_ids: Vec<ObjectId> = (0..count).map(|_| doc.new_object_id()).collect();
    let root_id = doc.new_object_id();
    let (k, extra) = build(&mut doc, &page_ids, root_id);
    let mut root = dictionary! { "Type" => "StructTreeRoot", "K" => k };
    root.extend(&extra);
    doc.objects.insert(root_id, Object::Dictionary(root));
    for (key, page_id) in (0i64..).zip(&page_ids) {
        doc.objects.insert(
            *page_id,
            Object::Dictionary(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "StructParents" => key,
            }),
        );
    }
    let kids: Vec<Object> = page_ids.iter().map(|id| (*id).into()).collect();
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
        "StructTreeRoot" => root_id,
        "MarkInfo" => dictionary! { "Marked" => true },
    });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn struct_roles_and_mcids() {
    let pdf = corpus("pdfjs-structure-simple.pdf");
    let tree = pdf.struct_tree().unwrap();
    assert_eq!(tree.roots.len(), 1);
    let doc = &tree.elems[tree.roots[0]];
    assert_eq!(doc.role, "Document");
    assert_eq!(doc.lang.as_deref(), Some("en-US"));
    assert_eq!(doc.id.as_deref(), Some("node00000010"));
    let roles: Vec<&str> = doc
        .children
        .iter()
        .map(|&c| tree.elems[c].role.as_str())
        .collect();
    assert_eq!(roles, ["H1", "P", "H2", "P"]);
    // The marked content sits on NonStruct children; the ParentTree names them.
    for (mcid, &heading) in doc.children.iter().enumerate() {
        let leaf = pdf.role_of(1, mcid as u32).unwrap();
        assert_eq!(tree.elems[leaf].role, "NonStruct");
        assert_eq!(tree.elems[leaf].mcids, [mcid as u32]);
        assert_eq!(tree.elems[leaf].page, Some(1));
        assert_eq!(parent_of(tree, leaf), Some(heading));
        assert_eq!(tree.elems[leaf].parent, Some(heading));
    }
    // Walking up from the first marked content reaches the H1, then the root.
    let mut up = pdf.role_of(1, 0);
    let mut roles = Vec::new();
    while let Some(i) = up {
        roles.push(tree.elems[i].role.as_str());
        up = tree.elems[i].parent;
    }
    assert_eq!(roles, ["NonStruct", "H1", "Document"]);
    assert_eq!(doc.parent, None);
    assert_eq!(pdf.role_of(1, 4), None);
    assert_eq!(pdf.role_of(2, 0), None);
}

/// The page of a marked content reference wins over the one of its element, and a reference
/// into a form names it; one to another stream (that of the page) or to no stream does not.
/// An element without a page has the one of its first reference, also for content that says
/// none.
#[test]
fn a_reference_says_where_its_content_is() {
    let pdf = tagged_on(2, |doc, pages, root| {
        let (page, next) = (pages[0], pages[1]);
        let entry = |more: Dictionary| {
            let mut d = dictionary! { "Type" => "MCR" };
            d.extend(&more);
            Object::Dictionary(d)
        };
        let mut stream = |kind: Dictionary| doc.add_object(lopdf::Stream::new(kind, Vec::new()));
        let form = stream(dictionary! { "Type" => "XObject", "Subtype" => "Form" });
        let picture = stream(dictionary! { "Type" => "XObject", "Subtype" => "Image" });
        let content = stream(dictionary! {});
        let list = vec![
            0.into(),
            entry(dictionary! { "MCID" => 1, "Pg" => next, "Stm" => form }),
            entry(dictionary! { "MCID" => 2 }),
            // A reference to a page that is none says nothing.
            entry(dictionary! { "MCID" => 3, "Pg" => root }),
            entry(dictionary! { "MCID" => 4, "Stm" => content }),
            entry(dictionary! { "MCID" => 5, "Stm" => picture }),
            entry(dictionary! { "MCID" => 6, "Stm" => page }),
            entry(dictionary! { "MCID" => 7, "Pg" => next }),
            entry(dictionary! { "MCID" => 8, "Pg" => page }),
        ];
        let own = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => root, "Pg" => page, "K" => list.clone(),
        });
        let none = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => root, "K" => list,
        });
        (Object::Array(vec![own.into(), none.into()]), dictionary! {})
    });
    let tree = pdf.struct_tree().unwrap();
    let places = |k: usize| -> Vec<(u32, Option<u32>, bool)> {
        let content = tree.elems[tree.roots[k]].content();
        content
            .map(|(m, at)| (m, at.page, at.stream.is_some()))
            .collect()
    };
    let at = |pages: [u32; 9]| -> Vec<(u32, Option<u32>, bool)> {
        (0..9)
            .map(|m| (m, Some(pages[m as usize]), m == 1))
            .collect()
    };
    assert_eq!(tree.elems[tree.roots[0]].page, Some(1));
    assert_eq!(places(0), at([1, 2, 1, 1, 1, 1, 1, 2, 1]));
    assert_eq!(tree.elems[tree.roots[1]].page, Some(2));
    assert_eq!(places(1), at([2, 2, 2, 2, 2, 2, 2, 2, 1]));
    // Only the content elsewhere has a place of its own.
    let apart = |k: usize| -> Vec<usize> {
        let places = &tree.elems[tree.roots[k]].places;
        places.iter().map(|p| p.0).collect()
    };
    assert_eq!((apart(0), apart(1)), (vec![1, 7], vec![1, 8]));
}

/// Content on the page of its element takes no place of its own, however it is written: a large
/// tagged file does not spend the object limit on them. Content on another page does.
#[test]
fn only_content_elsewhere_takes_room_for_its_place() {
    let numbers = |of: usize| {
        move |doc: &mut Document, pages: &[ObjectId], root: ObjectId| {
            let entry =
                |m: i64| dictionary! { "Type" => "MCR", "MCID" => m, "Pg" => pages[of] }.into();
            let elem = doc.add_object(dictionary! {
                "Type" => "StructElem", "S" => "P", "P" => root, "Pg" => pages[0],
                "K" => (0..1_000).map(entry).collect::<Vec<Object>>(),
            });
            (Object::Array(vec![elem.into()]), dictionary! {})
        }
    };
    // The smallest object limit that reads all of it.
    let least = |of: usize| {
        let bytes = tagged_bytes(2, numbers(of));
        let (mut low, mut high) = (0, 1 << 30);
        while high - low > 1 {
            let limits = Limits {
                max_object_bytes: low + (high - low) / 2,
                ..Limits::default()
            };
            let read = Pdf::open(&bytes, None, &limits, &|| false).is_ok_and(|pdf| {
                let tree = pdf.struct_tree().unwrap();
                tree.elems.first().is_some_and(|e| e.mcids.len() == 1_000)
            });
            *(if read { &mut high } else { &mut low }) = limits.max_object_bytes;
        }
        high
    };
    let place = size_of::<(usize, McidPlace)>() as u64;
    assert_eq!(least(1) - least(0), 1_000 * place);
}

#[test]
fn role_map_applied() {
    let pdf = tagged(|doc, page, root| {
        let leaf = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "Fancy", "P" => root, "Pg" => page, "K" => 0,
        });
        let footnote = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "Loop", "P" => root, "Pg" => page,
            "K" => vec![Object::Dictionary(dictionary! { "MCID" => 1 })],
        });
        let parents = doc.add_object(Object::Array(vec![leaf.into(), footnote.into()]));
        (
            Object::Array(vec![leaf.into(), footnote.into()]),
            dictionary! {
                // A chain of two hops, and a loop that ends where it started.
                "RoleMap" => dictionary! { "Fancy" => "Heading1", "Heading1" => "H1", "Loop" => "Loop2", "Loop2" => "Loop" },
                "ParentTree" => dictionary! { "Nums" => vec![0.into(), parents.into()] },
            },
        )
    });
    let tree = pdf.struct_tree().unwrap();
    let roles: Vec<&str> = tree
        .roots
        .iter()
        .map(|&r| tree.elems[r].role.as_str())
        .collect();
    assert_eq!(roles[0], "H1");
    // A role map loop keeps the last role reached before the loop, and says so.
    assert_eq!(roles[1], "Loop2");
    assert!(
        pdf.issues()
            .iter()
            .any(|i| i.kind == IssueKind::Damaged && i.what.contains("Loop")),
        "{:?}",
        pdf.issues()
    );
    assert_eq!(pdf.role_of(1, 0), Some(tree.roots[0]));
    assert_eq!(pdf.role_of(1, 1), Some(tree.roots[1]));
    // The same row by its key, and no row or no number.
    assert_eq!(pdf.struct_parents(1), Some(0));
    assert_eq!(pdf.struct_parents(2), None);
    assert_eq!(pdf.role_at(0, 1), Some(tree.roots[1]));
    assert_eq!(pdf.role_at(0, 2), None);
    assert_eq!(pdf.role_at(1, 0), None);
    assert_eq!(tree.elems[tree.roots[1]].mcids, [1]);
}

#[test]
fn alt_texts() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/corpus/pdf/nist-sp800-53r5.pdf");
    if !path.exists() {
        eprintln!("skipped: {} is not fetched", path.display());
        return;
    }
    let nist = corpus("nist-sp800-53r5.pdf");
    let nist = nist.struct_tree().unwrap();
    assert_eq!(nist.elems.iter().filter(|e| e.alt.is_some()).count(), 36);
    assert!(nist.elems.iter().any(|e| {
        e.alt
            .as_deref()
            .is_some_and(|a| a.starts_with("Table C-20 provides a summary"))
    }));
}

#[test]
fn table_headers() {
    let irs = corpus("irs-f1040-2025.pdf");
    let irs = irs.struct_tree().unwrap();
    let th = irs
        .elems
        .iter()
        .find(|e| {
            e.role == "TH"
                && e.id.as_deref()
                    == Some(
                        "topmostSubform[0].Page1[0].Table_Dependents[0].Header[0].Dependent1[0]",
                    )
        })
        .unwrap();
    assert_eq!(th.col_span, 1);
    assert_eq!(th.row_span, 1);
    let td = irs
        .elems
        .iter()
        .find(|e| e.role == "TD" && !e.headers.is_empty())
        .unwrap();
    assert!(td.headers[0].starts_with("topmostSubform[0].Page1[0].Table_Dependents[0].Header[0]."));
    // Each header names a TH by its /ID.
    for h in &td.headers {
        assert!(
            irs.elems
                .iter()
                .any(|e| e.role == "TH" && e.id.as_deref() == Some(h)),
            "{h}"
        );
    }
}

#[test]
fn spans_scope_and_actual_text() {
    let pdf = tagged(|doc, page, root| {
        let th = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "TH", "P" => root, "Pg" => page, "K" => 0,
            "A" => vec![
                Object::Dictionary(dictionary! { "O" => "Layout", "Placement" => "Block" }),
                Object::Integer(0),
                Object::Dictionary(dictionary! { "O" => "Table", "Scope" => "Column", "ColSpan" => 2, "RowSpan" => 3 }),
            ],
            "ActualText" => Object::string_literal("Total"),
            "Alt" => Object::string_literal("Sum"),
        });
        (Object::Reference(th), Dictionary::new())
    });
    let tree = pdf.struct_tree().unwrap();
    let th = &tree.elems[tree.roots[0]];
    assert_eq!(th.scope.as_deref(), Some("Column"));
    assert_eq!((th.col_span, th.row_span), (2, 3));
    assert_eq!(th.actual_text.as_deref(), Some("Total"));
    assert_eq!(th.alt.as_deref(), Some("Sum"));
    assert!(th.headers.is_empty());
}

#[test]
fn struct_tree_cycle_is_damaged() {
    let pdf = tagged(|doc, page, root| {
        let a = doc.new_object_id();
        let b = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "P" => a, "Pg" => page, "K" => vec![Object::Integer(0), a.into()],
        });
        doc.objects.insert(
            a,
            Object::Dictionary(dictionary! {
                "Type" => "StructElem", "S" => "Sect", "P" => root, "K" => vec![b.into()],
            }),
        );
        (Object::Reference(a), Dictionary::new())
    });
    let tree = pdf.struct_tree().unwrap();
    assert_eq!(tree.elems.len(), 2);
    let sect = &tree.elems[tree.roots[0]];
    assert_eq!(sect.role, "Sect");
    let p = &tree.elems[sect.children[0]];
    assert_eq!(p.role, "P");
    assert_eq!(p.mcids, [0]);
    // The page is inherited down the tree, and the loop back to Sect is not followed.
    assert_eq!(p.page, Some(1));
    assert!(p.children.is_empty());
    assert!(
        pdf.issues()
            .iter()
            .any(|i| i.kind == IssueKind::Damaged && i.location == "structure tree"),
        "{:?}",
        pdf.issues()
    );
}

#[test]
fn untagged_file_has_no_tree() {
    assert!(corpus("pypdf-annotated.pdf").struct_tree().is_none());
    assert_eq!(corpus("pypdf-annotated.pdf").role_of(1, 0), None);
}

#[test]
fn long_role_map_chain_is_a_limit() {
    let pdf = tagged(|doc, page, root| {
        let leaf = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "R0", "P" => root, "Pg" => page,
        });
        let mut map = Dictionary::new();
        for i in 0..40 {
            map.set(
                format!("R{i}"),
                Object::Name(format!("R{}", i + 1).into_bytes()),
            );
        }
        (Object::Reference(leaf), dictionary! { "RoleMap" => map })
    });
    let tree = pdf.struct_tree().unwrap();
    assert_eq!(tree.elems[0].role, "R32");
    assert!(
        pdf.issues()
            .iter()
            .any(|i| i.kind == IssueKind::Limit && i.location == "structure tree"),
        "{:?}",
        pdf.issues()
    );
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Facts, verdicts and reasons of pictures.

use rezzer_model::{
    Asset, Block, CellMedia, CodeScan, Cover, Document, Facets, PageCause, PictureFacts,
    PixelColour, PlaceFacts, ReaderCall, Reason, Verdict, Zone,
};
use serde_json::json;

/// The verdict, the words and the JSON name of a reason. The match has no wildcard: a new
/// reason does not compile until it stands here.
fn expected(reason: &Reason) -> (Verdict, &'static str, &'static str) {
    use Verdict::{CheckLayout, NeedsVision, NotNeeded};
    match reason {
        Reason::CodeFills => (NotNeeded, "the code fills the picture", "code_fills"),
        Reason::MarkedDecorative => (
            NotNeeded,
            "marked decorative by the author",
            "marked_decorative",
        ),
        Reason::TinyPicture { .. } => (
            NotNeeded,
            "too small to show content (1 by 1 pixels)",
            "tiny_picture",
        ),
        Reason::PageFurniture { .. } => (NotNeeded, "repeated page furniture", "page_furniture"),
        Reason::PageLogo => (
            NotNeeded,
            "small logo in the top or bottom band or a corner of the page",
            "page_logo",
        ),
        Reason::SmallRepeated { .. } => (NotNeeded, "small icon, repeated", "small_repeated"),
        Reason::SmallInChrome => (
            NotNeeded,
            "small logo in the page chrome",
            "small_in_chrome",
        ),
        Reason::SmallInSignature => (
            NotNeeded,
            "small logo in the mail signature",
            "small_in_signature",
        ),
        Reason::DataInDocument => (
            CheckLayout,
            "its data is in this document",
            "data_in_document",
        ),
        Reason::TextInDocument => (
            CheckLayout,
            "its text is in this document",
            "text_in_document",
        ),
        Reason::TextKeptAsLaidOut => (
            CheckLayout,
            "a picture of text kept as laid out; its text is in this document",
            "text_kept_as_laid_out",
        ),
        Reason::NothingCovers => (NeedsVision, "no text or data covers it", "nothing_covers"),
        Reason::NoTextLayer => (NeedsVision, "no text layer", "no_text_layer"),
        Reason::UnmappedGlyphs => (
            NeedsVision,
            "glyphs without a Unicode mapping",
            "unmapped_glyphs",
        ),
        Reason::TextLayerCoversPart => (
            NeedsVision,
            "a text layer covers only part of it",
            "text_layer_covers_part",
        ),
        Reason::CodeUnread => (NeedsVision, "a code could not be read", "code_unread"),
        Reason::CodeFillsPart => (
            NeedsVision,
            "a code fills only part of it",
            "code_fills_part",
        ),
        Reason::TooManyPictures => (
            NeedsVision,
            "too many pictures on the page to tell them apart",
            "too_many_pictures",
        ),
        Reason::DecorativeAtSomePlaces => (
            NeedsVision,
            "marked decorative at some places only",
            "decorative_at_some_places",
        ),
    }
}

/// `examples` holds each reason once: the same kinds as the schema of [`Reason`], which is
/// made from the variants themselves, so a reason that is missing in `examples` is noticed.
#[test]
fn examples_hold_every_reason_once() {
    let schema = serde_json::to_value(schemars::schema_for!(Reason)).unwrap();
    let mut variants: Vec<String> = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            let kind = &v["properties"]["kind"]["const"];
            kind.as_str().unwrap_or_else(|| panic!("{v}")).to_string()
        })
        .collect();
    variants.sort_unstable();
    assert_eq!(variants.len(), 19, "{variants:?}");
    let mut kinds: Vec<_> = Reason::examples().iter().map(|r| expected(r).2).collect();
    kinds.sort_unstable();
    assert_eq!(kinds, variants);
}

#[test]
fn every_reason_has_its_verdict() {
    for reason in Reason::examples() {
        assert_eq!(reason.verdict(), expected(&reason).0, "{reason:?}");
    }
}

#[test]
fn reason_words_are_fixed() {
    for reason in Reason::examples() {
        // The values are the test's own, so the words do not hang on those of `examples`.
        let reason = match reason {
            Reason::TinyPicture { .. } => Reason::TinyPicture {
                width: 1,
                height: 1,
            },
            Reason::PageFurniture { .. } => Reason::PageFurniture { pages: 12, of: 12 },
            other => other,
        };
        assert_eq!(reason.words(), expected(&reason).1);
    }
    assert_eq!(
        Reason::TinyPicture {
            width: 2,
            height: 40
        }
        .words(),
        "too small to show content (2 by 40 pixels)"
    );
}

#[test]
fn no_dash_in_reason_words() {
    for reason in Reason::examples() {
        let words = reason.words();
        assert!(!words.contains(['\u{2013}', '\u{2014}']), "{words}");
    }
}

/// A reason is an object tagged by `kind`, with its values beside it, and reads back.
#[test]
fn reasons_and_verdicts_round_trip() {
    for reason in Reason::examples() {
        let v = serde_json::to_value(&reason).unwrap();
        assert_eq!(v["kind"], expected(&reason).2);
        assert_eq!(serde_json::from_value::<Reason>(v).unwrap(), reason);
    }
    assert_eq!(
        serde_json::to_value(Reason::PageFurniture { pages: 3, of: 4 }).unwrap(),
        json!({"kind": "page_furniture", "pages": 3, "of": 4})
    );
    for (verdict, name) in [
        (Verdict::NeedsVision, "needs_vision"),
        (Verdict::NotNeeded, "not_needed"),
        (Verdict::CheckLayout, "check_layout"),
    ] {
        assert_eq!(serde_json::to_value(verdict).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<Verdict>(json!(name)).unwrap(),
            verdict
        );
    }
}

/// An asset without facts writes only the keys it had in 0.2.0, and assets as 0.2.0 wrote them
/// read and are written again without a change.
#[test]
fn asset_json_keeps_needs_vision_and_reads_old_json() {
    let asset = Asset {
        needs_vision: true,
        ..Asset::default()
    };
    assert_eq!(
        serde_json::to_value(&asset).unwrap(),
        json!({"id": "", "sha256": "", "mime": "", "needs_vision": true})
    );

    // The `assets` as v0.2.0 wrote them for an invented invoice, in
    // `v0.2.0:crates/readers/rezzer-read-pdf/tests/snapshots/business__synthetic_invoice_json.snap`.
    let old = include_str!("fixtures/assets-0.2.0.json");
    let assets: Vec<Asset> = serde_json::from_str(old).unwrap();
    assert_eq!(assets.len(), 2);
    for a in &assets {
        assert!(!a.needs_vision);
        assert!(a.vision_note.is_some());
        assert_eq!(
            (&a.facts, a.verdict, &a.reason, a.places),
            (&None, None, &None, 0)
        );
    }
    assert_eq!(assets[1].codes.len(), 1);
    assert_eq!(
        serde_json::to_value(&assets).unwrap(),
        serde_json::from_str::<serde_json::Value>(old).unwrap()
    );
}

/// An asset with every fact and its verdict goes to JSON and back.
#[test]
fn picture_facts_round_trip() {
    let facts = PictureFacts {
        width: Some(1200),
        height: Some(800),
        bit_depth: Some(8),
        colour: Some(PixelColour::GrayAlpha),
        encoding: Some("DCTDecode".into()),
        identity: Some("sha256:00".into()),
        codes: CodeScan::Read { cover: [0.5, 0.25] },
        cover: Some(Cover::TextLayer { share: 0.75 }),
        page: Some(PageCause {
            no_text_layer: true,
            unmapped: true,
            ocr_layer: true,
            pictures: 3,
            share: 0.5,
        }),
        reader: Some(ReaderCall::Furniture { pages: 3, of: 4 }),
    };
    let reason = Reason::PageFurniture { pages: 3, of: 4 };
    let asset = Asset {
        facts: Some(facts),
        verdict: Some(reason.verdict()),
        reason: Some(reason),
        places: 3,
        ..Asset::default()
    };
    let v = serde_json::to_value(&asset).unwrap();
    assert_eq!(v["verdict"], "not_needed");
    assert_eq!(v["places"], 3);
    assert_eq!(v["facts"]["colour"], "gray_alpha");
    assert_eq!(
        v["facts"]["codes"],
        json!({"kind": "read", "cover": [0.5, 0.25]})
    );
    assert_eq!(
        v["facts"]["cover"],
        json!({"kind": "text_layer", "share": 0.75})
    );
    assert_eq!(
        v["facts"]["reader"],
        json!({"kind": "furniture", "pages": 3, "of": 4})
    );
    assert_eq!(serde_json::from_value::<Asset>(v).unwrap(), asset);

    let not_scanned = CodeScan::NotScanned {
        why: "no decoder for AVIF".into(),
    };
    let v = serde_json::to_value(&not_scanned).unwrap();
    assert_eq!(
        v,
        json!({"kind": "not_scanned", "why": "no decoder for AVIF"})
    );
    assert_eq!(serde_json::from_value::<CodeScan>(v).unwrap(), not_scanned);
}

/// Types without any fact write nothing and read from nothing.
#[test]
fn empty_facts_write_no_keys() {
    assert_eq!(
        serde_json::to_value(PictureFacts::default()).unwrap(),
        json!({})
    );
    assert_eq!(
        serde_json::to_value(PlaceFacts::default()).unwrap(),
        json!({})
    );
    assert_eq!(serde_json::to_value(Facets::default()).unwrap(), json!({}));
    let facts: PictureFacts = serde_json::from_value(json!({})).unwrap();
    assert_eq!(facts, PictureFacts::default());
    assert_eq!(facts.codes, CodeScan::NotTried);
    let place: PlaceFacts = serde_json::from_value(json!({})).unwrap();
    assert_eq!(place, PlaceFacts::default());
}

/// The facts of a place go to JSON and back, on a block and in a table cell; a place without
/// facts writes no `place` key.
#[test]
fn media_place_round_trips() {
    let place = PlaceFacts {
        decorative: true,
        zone: Some(Zone::Signature),
        logo_place: true,
        page: Some(2),
        share: Some(0.25),
        bounds: Some([40.0, 30.0, 100.0, 60.0]),
        width: Some("50%".into()),
        height: Some("40".into()),
    };
    let block = |place| Block::Media {
        asset: "pic1".into(),
        alt: None,
        anchor: None,
        place,
    };
    let full = block(Some(Box::new(place.clone())));
    let v = serde_json::to_value(&full).unwrap();
    assert_eq!(v["place"]["zone"], "signature");
    assert_eq!(serde_json::from_value::<Block>(v).unwrap(), full);

    let bare = block(None);
    let v = serde_json::to_value(&bare).unwrap();
    assert_eq!(v, json!({"type": "media", "asset": "pic1"}));
    assert_eq!(serde_json::from_value::<Block>(v).unwrap(), bare);

    let cell = |place| CellMedia {
        asset: "pic1".into(),
        alt: None,
        place,
    };
    let full = cell(Some(Box::new(place)));
    let v = serde_json::to_value(&full).unwrap();
    assert_eq!(v["place"]["page"], 2);
    assert_eq!(serde_json::from_value::<CellMedia>(v).unwrap(), full);
    assert_eq!(
        serde_json::to_value(cell(None)).unwrap(),
        json!({"asset": "pic1"})
    );
}

/// The schema of the model JSON names the new keys and requires none of them.
#[test]
fn schema_names_the_picture_keys_as_optional() {
    let schema = serde_json::to_value(schemars::schema_for!(Document)).unwrap();
    let defs = &schema["$defs"];
    for (of, keys) in [
        ("Asset", &["facts", "verdict", "reason", "places"][..]),
        ("CellMedia", &["place"][..]),
        ("Facets", &["text_cover"][..]),
    ] {
        let required = defs[of]["required"].as_array();
        for key in keys {
            assert!(
                defs[of]["properties"][*key].is_object(),
                "{of} has no {key}"
            );
            assert!(
                !required.is_some_and(|r| r.iter().any(|k| k == key)),
                "{of} requires {key}"
            );
        }
    }
    assert!(
        defs["Asset"]["required"]
            .as_array()
            .is_some_and(|r| r.iter().any(|k| k == "sha256")),
        "the check above reads the right place"
    );
    let media = defs["Block"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["properties"]["type"]["const"] == "media")
        .unwrap();
    assert!(media["properties"]["place"].is_object());
    assert!(
        !media["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "place")
    );
}

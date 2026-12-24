// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Style sheets of a page (spec 14): `style` elements by scope (the document, each shadow
//! root), style sheet parts a `link rel=stylesheet` or an `@import` resolves to, and the style
//! sheets that are listed, not read.

use std::cell::Cell;
use std::collections::BTreeMap;

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Block, LossReason, plain_text};

#[derive(Default)]
struct Parts {
    by_address: BTreeMap<String, (String, Vec<u8>)>,
    cut: BTreeMap<String, u64>,
    types: BTreeMap<String, String>,
    calls: Cell<u64>,
}

impl Parts {
    fn with(mut self, address: &str, id: &str, css: &str) -> Self {
        self.by_address
            .insert(address.into(), (id.into(), css.as_bytes().to_vec()));
        self
    }

    fn typed(mut self, address: &str, media_type: &str) -> Self {
        self.types.insert(address.into(), media_type.into());
        self
    }

    fn cut(mut self, address: &str, size: u64) -> Self {
        self.cut.insert(address.into(), size);
        self
    }
}

impl PartResolver for Parts {
    fn resolve(&self, written: &str, resolved: &str) -> Result<PartRef<'_>, PartMiss> {
        self.calls.set(self.calls.get() + 1);
        if let Some(&size) = self.cut.get(resolved) {
            return Err(PartMiss::Cut {
                size,
                part: resolved.to_owned(),
            });
        }
        let (id, bytes) = self
            .by_address
            .get(resolved)
            .or_else(|| self.by_address.get(written))
            .ok_or(PartMiss::NotFound)?;
        Ok(PartRef {
            id: id.clone(),
            media_type: self
                .types
                .get(resolved)
                .cloned()
                .unwrap_or_else(|| "text/css".into()),
            charset: None,
            bytes,
            location: None,
        })
    }
}

const BASE: &str = "https://example.org/p/";

fn read_with(html: &str, parts: Option<&Parts>, caps: &Caps) -> Body {
    let input = BodyInput {
        bytes: html.as_bytes(),
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: parts.map(|_| BASE),
        resolver: parts.map(|p| p as &dyn PartResolver),
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps,
    };
    read_body(
        &input,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_with(html, None, &Caps::default())
}

fn read_parts(html: &str, parts: &Parts) -> Body {
    read_with(html, Some(parts), &Caps::default())
}

/// The text of every paragraph and heading, in order, one per line.
fn text(body: &Body) -> String {
    fn walk(blocks: &[Block], out: &mut Vec<String>) {
        for b in blocks {
            match b {
                Block::Paragraph { inlines, .. } | Block::Heading { inlines, .. } => {
                    out.push(plain_text(inlines))
                }
                Block::Section { blocks, .. } => walk(blocks, out),
                _ => out.push(format!("{b:?}")),
            }
        }
    }
    let mut out = Vec::new();
    walk(&body.blocks, &mut out);
    out.join("\n")
}

fn loss<'a>(body: &'a Body, why: LossReason, needle: &str) -> Option<&'a rezzer_model::Loss> {
    body.losses
        .iter()
        .find(|l| l.why == why && l.what.contains(needle))
}

#[test]
fn shadow_style_hides_only_inside_its_root() {
    let body = read(
        "<style>.doc{display:none}</style>\
         <my-el><template shadowrootmode=open><style>.x{display:none}</style>\
         <p class=x>SHADOWHIDDEN</p><p class=doc>SHADOWDOC</p><slot></slot></template>\
         <p class=x>SLOTTEDX</p></my-el>\
         <p class=x>LIGHTX</p><p class=doc>DOCHIDDEN</p>",
    );
    let t = text(&body);
    // The shadow sheet hides inside its tree only; the document sheet does not reach into it.
    assert!(
        !t.contains("SHADOWHIDDEN") && !t.contains("DOCHIDDEN"),
        "{t}"
    );
    assert!(t.contains("SHADOWDOC"), "{t}");
    // A slotted light child is in the document tree: the shadow sheet does not reach it.
    assert!(t.contains("SLOTTEDX") && t.contains("LIGHTX"), "{t}");
    assert_eq!(
        t.lines().collect::<Vec<_>>(),
        ["SHADOWDOC", "SLOTTEDX", "LIGHTX"]
    );
}

#[test]
fn stylesheet_part_hides_content_and_is_used() {
    let parts = Parts::default()
        .with(&format!("{BASE}s.css"), "css1", ".ad{display:none}")
        .with(&format!("{BASE}print.css"), "css2", ".k{display:none}")
        .with(&format!("{BASE}alt.css"), "css3", ".alt{display:none}");
    let body = read_parts(
        "<head><link rel=stylesheet href=s.css>\
         <link rel=stylesheet media=print href=print.css>\
         <link rel=\"alternate stylesheet\" title=Alt href=alt.css></head>\
         <p class=ad>ADTEXT</p><p class=k>PRINTKEPT</p><p class=alt>ALTKEPT</p><p>KEPT</p>",
        &parts,
    );
    let t = text(&body);
    assert!(!t.contains("ADTEXT"), "{t}");
    // A print sheet hides nothing on screen; an alternate sheet is off until chosen.
    assert!(
        t.contains("PRINTKEPT") && t.contains("ALTKEPT") && t.contains("KEPT"),
        "{t}"
    );
    assert_eq!(body.used_parts, ["css1", "css2"]);
    assert!(
        loss(&body, LossReason::Unsupported, "ADTEXT").is_some(),
        "{:?}",
        body.losses
    );
}

#[test]
fn a_link_inside_a_shadow_root_styles_that_root() {
    let parts = Parts::default().with(&format!("{BASE}w.css"), "w", ".x{display:none}");
    let body = read_parts(
        "<my-el><template shadowrootmode=open><link rel=stylesheet href=w.css>\
         <p class=x>SHADOWX</p><slot></slot></template><p class=x>SLOTX</p></my-el>\
         <p class=x>LIGHTX</p>",
        &parts,
    );
    let t = text(&body);
    assert!(!t.contains("SHADOWX"), "{t}");
    assert!(t.contains("SLOTX") && t.contains("LIGHTX"), "{t}");
    assert_eq!(body.used_parts, ["w"]);
}

#[test]
fn import_loop_between_parts_ends() {
    let parts = Parts::default()
        .with(
            &format!("{BASE}a.css"),
            "a",
            "@import \"b.css\"; .a{display:none}",
        )
        .with(
            &format!("{BASE}b.css"),
            "b",
            "@import url(a.css); @import 'b.css'; .b{display:none}",
        );
    let body = read_parts(
        "<link rel=stylesheet href=a.css><style>@import 'a.css';</style>\
         <p class=a>ATEXT</p><p class=b>BTEXT</p><p>KEPT</p>",
        &parts,
    );
    let t = text(&body);
    assert_eq!(t, "KEPT");
    assert_eq!(body.used_parts, ["a", "b"]);
    // Each part is read once: its address is looked up once.
    assert_eq!(parts.calls.get(), 2);
}

#[test]
fn import_depth_both_ways() {
    let parts = Parts::default()
        .with(
            &format!("{BASE}one.css"),
            "one",
            "@import \"two.css\"; .one{display:none}",
        )
        .with(&format!("{BASE}two.css"), "two", ".two{display:none}")
        .with(&format!("{BASE}solo.css"), "solo", ".solo{display:none}");
    let caps = Caps {
        max_import_depth: 1,
        ..Caps::default()
    };
    // Two levels: the first is read, the second is past the limit and named.
    let body = read_with(
        "<style>@import \"one.css\";</style><p class=one>ONE</p><p class=two>TWO</p>",
        Some(&parts),
        &caps,
    );
    let t = text(&body);
    assert!(!t.contains("ONE") && t.contains("TWO"), "{t}");
    assert_eq!(body.used_parts, ["one"]);
    let l = loss(&body, LossReason::Limit, "two.css").expect("a limit loss");
    assert!(l.what.contains("1 level"), "{}", l.what);
    // One level: read, no limit loss.
    let body = read_with(
        "<style>@import \"solo.css\";</style><p class=solo>SOLO</p><p>KEPT</p>",
        Some(&parts),
        &caps,
    );
    assert_eq!(text(&body), "KEPT");
    assert_eq!(body.used_parts, ["solo"]);
    assert!(
        !body.losses.iter().any(|l| l.why == LossReason::Limit),
        "{:?}",
        body.losses
    );
    // The same two levels under a limit of 2: both read.
    let caps = Caps {
        max_import_depth: 2,
        ..Caps::default()
    };
    let body = read_with(
        "<style>@import \"one.css\";</style><p class=one>ONE</p><p class=two>TWO</p><p>KEPT</p>",
        Some(&parts),
        &caps,
    );
    assert_eq!(text(&body), "KEPT");
    assert_eq!(body.used_parts, ["one", "two"]);
}

#[test]
fn a_cut_part_is_a_limit_loss_with_its_address() {
    let parts = Parts::default().cut(&format!("{BASE}big.css"), 99_000_000);
    let body = read_parts(
        "<link rel=stylesheet href=big.css><p class=x>KEPT</p>",
        &parts,
    );
    assert_eq!(text(&body), "KEPT");
    let l = loss(&body, LossReason::Limit, "big.css").expect("a limit loss");
    assert!(l.what.contains("99000000"), "{}", l.what);
    assert!(body.used_parts.is_empty());
}

#[test]
fn remote_and_local_style_sheets_are_listed_not_read() {
    let body = read(
        "<link rel=stylesheet href=\"https://cdn.example/site.css\">\
         <link rel=stylesheet href=\"Page_files/local.css\">\
         <style>@import url(https://cdn.example/more.css);</style><p>KEPT</p>",
    );
    assert_eq!(text(&body), "KEPT");
    let listed: Vec<(&str, &str, Option<&str>)> = body
        .embedded
        .iter()
        .map(|e| (e.kind.as_str(), e.name.as_str(), e.target.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [
            (
                "remote-resource",
                "remote style sheet 1",
                Some("https://cdn.example/site.css")
            ),
            (
                "local-resource",
                "local style sheet 1",
                Some("Page_files/local.css")
            ),
            (
                "remote-resource",
                "remote style sheet 2",
                Some("https://cdn.example/more.css")
            ),
        ]
    );
    let l = loss(&body, LossReason::NotImplemented, "style sheets").expect("a loss");
    assert!(
        l.what.contains("2 style sheets at remote addresses"),
        "{}",
        l.what
    );
    assert!(
        l.what
            .contains("1 style sheet at an address relative to the page"),
        "{}",
        l.what
    );
}

/// Carry 3 (B5b): style text the depth cap lifted out of a document `style` is read into the
/// document's sheet.
#[test]
fn a_style_below_the_depth_cap_is_read() {
    let page = format!(
        "<body>{}<style>.x{{display:none}}</style><p class=x>GONE</p><p>KEPT</p>",
        "<div>".repeat(300)
    );
    let body = read(&page);
    assert_eq!(text(&body), "KEPT", "{:?}", body.losses);
    assert!(
        loss(&body, LossReason::Uncertain, "hiding rules").is_none(),
        "{:?}",
        body.losses
    );
}

/// Carry 4 (B5b M9): an SVG `style` styles the page's HTML too, as in a browser.
#[test]
fn an_svg_style_hides_html_content() {
    let body = read(
        "<p><svg><style>.x{display:none}</style><rect width=\"1\"/></svg></p>\
         <p class=x>SVGHIDDEN</p><p>KEPT</p>",
    );
    let t = text(&body);
    assert!(!t.contains("SVGHIDDEN") && t.contains("KEPT"), "{t}");
}

/// Carry 2: a scoped style and slots read the same at depth 10 and depth 300.
#[test]
fn below_the_depth_cap_a_scoped_style_reads_as_above_it() {
    let cases = [
        "<my-el><template shadowrootmode=open><style>.x{display:none}</style>\
         <p class=x>SHADOWX</p><p>S2</p><slot name=t></slot><slot></slot></template>\
         <p class=x>LIGHTX</p><b slot=t>TITLE</b><i slot=none>UNSLOTTED</i></my-el>\
         <p class=x>AFTERX</p>",
        "<style>.d{display:none}</style><my-el><template shadowrootmode=open>\
         <p class=d>SHADOWD</p><slot></slot></template><p class=d>LIGHTD</p>L</my-el>",
        "<my-el><template shadowrootmode=open><div><style>.y{visibility:hidden}</style></div>\
         <p class=y>DEEPY</p><slot>FALLBACK</slot></template></my-el><p class=y>OUTY</p>",
    ];
    for case in cases {
        let page = |levels: usize| format!("<body>{}{case}", "<div>".repeat(levels));
        let ten = read(&page(10));
        for levels in [251, 252, 253, 254, 300] {
            let deep = read(&page(levels));
            assert_eq!(deep.blocks, ten.blocks, "{levels}: {case}");
        }
        assert!(
            !ten.losses
                .iter()
                .any(|l| l.what.contains("not fully checked")),
            "{:?}",
            ten.losses
        );
        let deep = read(&page(300));
        assert!(
            !deep
                .losses
                .iter()
                .any(|l| l.what.contains("not fully checked")),
            "{:?}",
            deep.losses
        );
    }
}

/// Review finding 1: an `@import` with a width media query is not read: spec 14 keeps what
/// such rules hide. `screen` and `all` are read, print is not; a link's media goes down the
/// import chain.
#[test]
fn import_media_follows_spec_14() {
    let parts = Parts::default()
        .with(&format!("{BASE}wide.css"), "wide", ".m{display:none}")
        .with(&format!("{BASE}scr.css"), "scr", ".s{display:none}")
        .with(&format!("{BASE}all.css"), "all", ".a{display:none}")
        .with(&format!("{BASE}pr.css"), "pr", ".p{display:none}")
        .with(&format!("{BASE}outer.css"), "outer", "@import 'inner.css';")
        .with(&format!("{BASE}inner.css"), "inner", ".i{display:none}");
    let body = read_parts(
        "<style>@import url(wide.css) (max-width: 600px); @import 'scr.css' screen; \
         @import 'all.css' all; @import 'pr.css' print;</style>\
         <link rel=stylesheet media=\"(max-width: 600px)\" href=outer.css>\
         <p class=m>MOBILE</p><p class=s>SCREEN</p><p class=a>ALL</p><p class=p>PRINT</p>\
         <p class=i>INNER</p>",
        &parts,
    );
    let t = text(&body);
    assert_eq!(t, "MOBILE\nPRINT\nINNER", "{:?}", body.losses);
    assert_eq!(body.used_parts, ["all", "inner", "outer", "scr"]);
    let l = loss(&body, LossReason::Uncertain, "@import").expect("a loss");
    assert!(l.what.starts_with("2 "), "{}", l.what);
}

/// Review finding 5: imports a browser ignores are not read.
#[test]
fn late_and_nested_imports_are_not_read() {
    let parts = Parts::default()
        .with(&format!("{BASE}late.css"), "late", ".l{display:none}")
        .with(&format!("{BASE}in.css"), "in", ".n{display:none}");
    let body = read_parts(
        "<style>.z{color:red} @import 'late.css';</style>\
         <style>@media screen { @import 'in.css'; }</style><p class=l>LATE</p><p class=n>IN</p>",
        &parts,
    );
    assert_eq!(text(&body), "LATE\nIN");
    assert!(body.used_parts.is_empty());
}

/// Review finding 7: a fragment never reaches into a shadow root, so a document link does not
/// keep a shadow element its own sheet hides.
#[test]
fn a_document_link_does_not_keep_a_shadow_element() {
    let body = read(
        "<a href=#t>go</a><my-el><template shadowrootmode=open><style>.v{display:none}</style>\
         <div id=t class=v>SHADOWTARGET</div><p>SHOWN</p></template></my-el>",
    );
    let t = text(&body);
    assert!(!t.contains("SHADOWTARGET") && t.contains("SHOWN"), "{t}");
}

/// Review finding 8: a sheet that imports itself at the depth limit is read once, no loss.
#[test]
fn a_self_import_at_the_depth_limit_is_no_loss() {
    let parts = Parts::default().with(
        &format!("{BASE}self.css"),
        "self",
        "@import 'self.css'; .x{display:none}",
    );
    let caps = Caps {
        max_import_depth: 0,
        ..Caps::default()
    };
    let body = read_with(
        "<link rel=stylesheet href=self.css><p class=x>X</p><p>KEPT</p>",
        Some(&parts),
        &caps,
    );
    assert_eq!(text(&body), "KEPT");
    assert_eq!(body.used_parts, ["self"]);
    assert!(
        !body.losses.iter().any(|l| l.why == LossReason::Limit),
        "{:?}",
        body.losses
    );
}

/// Review finding 9: sheets a browser does not apply: another `type`, a sheet of a style
/// sheet set that is not the preferred one, a `disabled` link, a part that is not CSS.
#[test]
fn sheets_a_browser_does_not_apply_are_not_read() {
    let parts = Parts::default()
        .with(&format!("{BASE}scss.css"), "scss", ".a{display:none}")
        .with(&format!("{BASE}t1.css"), "t1", ".t1{display:none}")
        .with(&format!("{BASE}t2.css"), "t2", ".t2{display:none}")
        .with(&format!("{BASE}off.css"), "off", ".o{display:none}")
        .with(&format!("{BASE}img.css"), "img", ".g{display:none}")
        .typed(&format!("{BASE}img.css"), "image/png")
        .with(&format!("{BASE}typed.css"), "typed", ".y{display:none}")
        .typed(&format!("{BASE}typed.css"), "Text/CSS; charset=utf-8");
    let body = read_parts(
        "<!DOCTYPE html><link rel=stylesheet type=text/x-scss href=scss.css>\
         <link rel=stylesheet title=One href=t1.css><link rel=stylesheet title=Two href=t2.css>\
         <link rel=stylesheet disabled href=off.css><link rel=stylesheet href=img.css>\
         <link rel=stylesheet type=\"TEXT/CSS\" href=typed.css>\
         <style type=text/less>.b{display:none}</style><style type=\"\">.c{display:none}</style>\
         <p class=a>SCSS</p><p class=t1>T1</p><p class=t2>T2</p><p class=o>OFF</p>\
         <p class=g>IMG</p><p class=y>TYPED</p><p class=b>LESS</p><p class=c>EMPTYTYPE</p>",
        &parts,
    );
    assert_eq!(text(&body), "SCSS\nT2\nOFF\nIMG\nLESS", "{:?}", body.losses);
    assert_eq!(body.used_parts, ["t1", "typed"]);
    assert!(
        loss(&body, LossReason::Unsupported, "image/png").is_some(),
        "{:?}",
        body.losses
    );
}

/// Review finding 11: the page-wide total of style sheet part bytes.
#[test]
fn the_part_bytes_of_a_page_have_a_total() {
    // Each part is under the limit on its own; the two together are over it.
    let a = format!(".a{{display:none}}{}", " ".repeat(44));
    let big = format!(".b{{display:none}}{}", " ".repeat(44));
    let parts = Parts::default()
        .with(&format!("{BASE}a.css"), "a", &a)
        .with(&format!("{BASE}big.css"), "big", &big);
    let caps = Caps {
        max_css_bytes: 100,
        ..Caps::default()
    };
    let body = read_with(
        "<link rel=stylesheet href=a.css><link rel=stylesheet href=big.css>\
         <p class=a>A</p><p class=b>B</p>",
        Some(&parts),
        &caps,
    );
    assert_eq!(text(&body), "B");
    assert_eq!(body.used_parts, ["a"]);
    let l = loss(&body, LossReason::Limit, "big.css").expect("a limit loss");
    assert!(l.what.contains("100 bytes"), "{}", l.what);
}

/// Review finding 11: a `data:` sheet is read but is no part; a missing `cid:` part and an
/// address that cannot be used are said.
#[test]
fn data_cid_and_unusable_sheets() {
    let parts = Parts::default();
    let body = read_parts(
        "<link rel=stylesheet href=\"data:text/css,.d%7Bdisplay:none%7D\">\
         <link rel=stylesheet href=\"cid:gone@x\"><link rel=stylesheet href=\"javascript:x\">\
         <p class=d>DATA</p><p>KEPT</p>",
        &parts,
    );
    assert_eq!(text(&body), "KEPT");
    assert!(body.used_parts.is_empty());
    assert!(
        loss(&body, LossReason::Damaged, "cid:gone@x").is_some(),
        "{:?}",
        body.losses
    );
    assert!(
        loss(&body, LossReason::Unsupported, "cannot be used").is_some(),
        "{:?}",
        body.losses
    );
}

/// Review finding 12: a part with no label is decoded in the page's encoding.
#[test]
fn a_part_without_a_label_takes_the_page_encoding() {
    let parts = Parts {
        by_address: [(
            format!("{BASE}l.css"),
            ("l".to_string(), b".\xE4x{display:none}".to_vec()),
        )]
        .into_iter()
        .collect(),
        ..Parts::default()
    };
    let page = b"<meta charset=windows-1252><link rel=stylesheet href=l.css>\
                 <p class=\"\xE4x\">GONE</p><p>KEPT</p>";
    let caps = Caps::default();
    let input = BodyInput {
        bytes: page,
        name: "page.html",
        transport_charset: None,
        declared_mime: None,
        base: Some(BASE),
        resolver: Some(&parts),
        container: "archive",
        anchor_prefix: "",
        asset_prefix: "",
        loss_prefix: "",
        chrome: Chrome::Off,
        extract_assets: false,
        caps: &caps,
    };
    let body = read_body(
        &input,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    );
    assert_eq!(text(&body), "KEPT");
}

/// Re-review N5: an at-rule a browser drops as unknown does not stop the imports after it.
#[test]
fn an_unknown_at_rule_does_not_stop_imports() {
    let parts = Parts::default().with(&format!("{BASE}h.css"), "h", ".h{display:none}");
    let body = read_parts(
        "<style>@foo bar; @import 'h.css';</style><p class=h>HIDDEN</p><p>KEPT</p>",
        &parts,
    );
    assert_eq!(text(&body), "KEPT");
    assert_eq!(body.used_parts, ["h"]);
}

/// Re-review N7: a document link to an element inside a shadow tree does not land, shown or
/// not.
#[test]
fn a_link_into_a_shadow_tree_does_not_land() {
    let body = read(
        "<a href=#t>go</a><my-el><template shadowrootmode=open><div id=t>SHADOWTARGET</div>\
         </template></my-el>",
    );
    assert!(text(&body).contains("SHADOWTARGET"));
    assert!(
        loss(&body, LossReason::Damaged, "that do not exist")
            .or_else(|| loss(&body, LossReason::Damaged, "that does not exist"))
            .is_some(),
        "{:?}",
        body.losses
    );
}

/// Re-review N8: the preferred style sheet set is named by the first titled sheet a browser
/// makes; a titled link whose part is not CSS makes none.
#[test]
fn a_titled_part_that_is_not_css_names_no_set() {
    let parts = Parts::default()
        .with(&format!("{BASE}plain.css"), "plain", ".p{display:none}")
        .typed(&format!("{BASE}plain.css"), "text/plain")
        .with(&format!("{BASE}h.css"), "h", ".h{display:none}");
    let body = read_parts(
        "<!DOCTYPE html><link rel=stylesheet title=First href=plain.css>\
         <link rel=stylesheet title=Main href=h.css><p class=p>P</p><p class=h>H</p>",
        &parts,
    );
    assert_eq!(text(&body), "P");
    assert_eq!(body.used_parts, ["h"]);
    let l = loss(&body, LossReason::Unsupported, "plain.css").expect("a loss");
    assert!(l.what.starts_with("1 style sheet is "), "{}", l.what);
}

/// Re-review N8: `<meta http-equiv=Default-Style>` names the preferred set.
#[test]
fn default_style_names_the_preferred_set() {
    let parts = Parts::default()
        .with(&format!("{BASE}a.css"), "a", ".a{display:none}")
        .with(&format!("{BASE}b.css"), "b", ".b{display:none}");
    let body = read_parts(
        "<!DOCTYPE html><meta http-equiv=Default-Style content=Two>\
         <link rel=stylesheet title=One href=a.css><link rel=stylesheet title=Two href=b.css>\
         <p class=a>A</p><p class=b>B</p>",
        &parts,
    );
    assert_eq!(text(&body), "A");
    assert_eq!(body.used_parts, ["b"]);
}

/// Re-review N8: in quirks mode a browser applies a sheet part of the same file whatever its
/// media type says.
#[test]
fn quirks_mode_applies_a_part_that_is_not_css() {
    let parts = Parts::default()
        .with(&format!("{BASE}plain.css"), "plain", ".p{display:none}")
        .typed(&format!("{BASE}plain.css"), "text/plain");
    let body = read_parts(
        "<link rel=stylesheet href=plain.css><p class=p>P</p><p>KEPT</p>",
        &parts,
    );
    assert_eq!(text(&body), "KEPT");
    assert_eq!(body.used_parts, ["plain"]);
}

/// Re-review 2 R4: with no base origin (no base, or a `cid:` base), an address with a host is
/// never the page's own: a quirks page does not apply a part from it whose type is not CSS. A
/// default port and user info do not change the origin.
#[test]
fn quirks_mode_needs_the_page_origin() {
    let other = "https://other.example/x.css";
    let parts = Parts::default()
        .with(other, "x", ".x{display:none}")
        .typed(other, "text/plain")
        .with("https://example.org:443/p/y.css", "y", ".y{display:none}")
        .typed("https://example.org:443/p/y.css", "text/plain");
    let html = format!("<link rel=stylesheet href=\"{other}\"><p class=x>OTHER</p><p>KEPT</p>");
    for base in [None, Some("cid:main@x")] {
        let caps = Caps::default();
        let input = BodyInput {
            bytes: html.as_bytes(),
            name: "page.html",
            transport_charset: None,
            declared_mime: None,
            base,
            resolver: Some(&parts),
            container: "archive",
            anchor_prefix: "",
            asset_prefix: "",
            loss_prefix: "",
            chrome: Chrome::Off,
            extract_assets: false,
            caps: &caps,
        };
        let body = read_body(
            &input,
            &mut BodyState::default(),
            &Budget::new(Limits::default()),
        );
        assert_eq!(text(&body), "OTHER\nKEPT", "{base:?}");
        assert!(body.used_parts.is_empty(), "{base:?}");
    }
    let body = read_parts(
        "<link rel=stylesheet href=\"https://example.org:443/p/y.css\"><p class=y>Y</p><p>KEPT</p>",
        &parts,
    );
    assert_eq!(text(&body), "KEPT");
}

/// A style sheet at an address from a root (`/w/load.php`) is not at an address relative to
/// the page: its loss names the root instead.
#[test]
fn a_style_sheet_from_the_root_has_its_own_reason() {
    let what = |html: &str| {
        let body = read(html);
        loss(&body, LossReason::NotImplemented, "style sheet")
            .expect("a loss")
            .what
            .clone()
    };
    let w = what("<link rel=stylesheet href=\"/w/load.php?x=1\"><p>KEPT</p>");
    assert!(
        w.starts_with(
            "1 style sheet at an address from the root of the site or disk the page came from \
             (starting with \"/\") was not read"
        ),
        "{w}"
    );
    let w = what(
        "<link rel=stylesheet href=\"/a.css\"><link rel=stylesheet href=\"b.css\">\
         <link rel=stylesheet href=\"/c.css\"><p>KEPT</p>",
    );
    assert!(
        w.starts_with(
            "3 style sheets (1 at an address relative to the page, 2 at addresses from the root"
        ),
        "{w}"
    );
    let w = what("<link rel=stylesheet href=\"b.css\"><p>KEPT</p>");
    assert!(
        w.starts_with("1 style sheet at an address relative to the page was not read"),
        "{w}"
    );
    let w = what("<link rel=stylesheet href=\"https://cdn.example/a.css\"><p>KEPT</p>");
    assert!(
        w.starts_with("1 style sheet at a remote address was not fetched"),
        "{w}"
    );
}

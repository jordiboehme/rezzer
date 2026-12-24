// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What an SVG picture file may hold (spec 12.3, review of B7c): the serialiser writes only
//! SVG elements and attributes from fixed lists, so no script, event handler, outside address
//! or style code reaches an asset, whether the SVG stands in the page or comes as bytes (a
//! `data:` URL or a part). Each review probe has its own test with its tokens.

use htmlparts::Caps;
use rezzer_html::{Body, BodyInput, BodyState, Chrome, PartMiss, PartRef, PartResolver, read_body};
use rezzer_limits::{Budget, Limits};
use rezzer_model::{Block, Inline, LossReason, Severity, plain_text};

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(w.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0xae, 0x42, 0x60, 0x82]);
    v
}

fn png_url(w: u32, h: u32) -> String {
    format!("data:image/png;base64,{}", b64(&png(w, h)))
}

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
        extract_assets: true,
        caps,
    }
}

fn read_with(html: &str, caps: &Caps) -> Body {
    read_body(
        &input(html.as_bytes(), caps),
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

fn read(html: &str) -> Body {
    read_with(html, &Caps::default())
}

/// Everything the body gives an agent, as JSON.
fn json(b: &Body) -> String {
    [
        serde_json::to_string(&b.blocks).unwrap(),
        serde_json::to_string(&b.assets).unwrap(),
        serde_json::to_string(&b.page).unwrap(),
        serde_json::to_string(&b.embedded).unwrap(),
        serde_json::to_string(&b.losses).unwrap(),
    ]
    .join("\n")
}

fn losses_with<'a>(body: &'a Body, word: &str) -> Vec<&'a rezzer_model::Loss> {
    body.losses
        .iter()
        .filter(|l| l.what.contains(word))
        .collect()
}

fn one_loss<'a>(body: &'a Body, word: &str, why: LossReason) -> &'a rezzer_model::Loss {
    let found = losses_with(body, word);
    assert_eq!(found.len(), 1, "{word}: {:?}", body.losses);
    assert_eq!(found[0].why, why, "{:?}", found[0]);
    assert_eq!(found[0].severity, Severity::Info, "{:?}", found[0]);
    found[0]
}

fn blob_text(b: &Body, asset: &str) -> String {
    let blob = b.blobs.iter().find(|x| x.asset == asset).expect("blob");
    String::from_utf8(blob.bytes.clone()).unwrap()
}

/// The inlines of every paragraph, in order.
fn paragraph_inlines(b: &Body) -> Vec<Inline> {
    b.blocks
        .iter()
        .filter_map(|x| match x {
            Block::Paragraph { inlines, .. } => Some(inlines.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn xhtml(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\" \
         xmlns:svg=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
         xmlns:ev=\"http://www.w3.org/2001/xml-events\"><head><title>t</title></head>\
         <body>{body}</body></html>"
    )
}

fn read_xhtml(body: &str) -> Body {
    let caps = Caps::default();
    let page = xhtml(body);
    let mut i = input(page.as_bytes(), &caps);
    i.declared_mime = Some("application/xhtml+xml");
    i.name = "page.xhtml";
    read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    )
}

/// Every blob as text.
fn blobs(b: &Body) -> String {
    b.blobs
        .iter()
        .map(|x| String::from_utf8_lossy(&x.bytes).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// No token in any asset's bytes, nor anywhere in what the body gives an agent.
fn clean_of(b: &Body, tokens: &[&str]) {
    let bytes = blobs(b);
    let all = json(b);
    for t in tokens {
        assert!(!bytes.contains(t), "{t} in the bytes: {bytes}");
        assert!(!all.contains(t), "{t} in the output: {all}");
    }
}

/// No token in any asset's bytes (the token may stand in the text, as text).
fn bytes_clean_of(b: &Body, tokens: &[&str]) {
    let bytes = blobs(b);
    for t in tokens {
        assert!(!bytes.contains(t), "{t} in the bytes: {bytes}");
    }
}

fn one_svg(b: &Body) -> String {
    let svgs: Vec<_> = b
        .assets
        .iter()
        .filter(|a| a.mime == "image/svg+xml")
        .collect();
    assert_eq!(svgs.len(), 1, "{:?}", b.assets);
    blob_text(b, &svgs[0].id)
}

/// A count loss of the SVG pictures, its number checked.
fn counted(b: &Body, word: &str, n: u32) {
    let l = one_loss(b, word, LossReason::NotImplemented);
    assert!(l.what.starts_with(&format!("{n} ")), "{}", l.what);
}

// One test per probe of the review (s1 to s25): its tokens reach no asset.

#[test]
fn probe_s1_xhtml_upper_case_onload() {
    let b = read_xhtml("<p><svg:svg ONLOAD=\"TOK1()\"><svg:rect width=\"1\"/></svg:svg></p>");
    clean_of(&b, &["TOK1"]);
    counted(&b, "event handler", 1);
}

#[test]
fn probe_s2_prefixed_event_attributes() {
    let b = read_xhtml(
        "<p><svg:svg><svg:rect xlink:onclick=\"TOK2()\" ev:onclick=\"TOK2b()\" \
         width=\"1\"/></svg:svg></p>",
    );
    clean_of(&b, &["TOK2"]);
    counted(&b, "event handler", 2);
    let b = read(
        "<p><svg><rect xlink:onclick=\"TOK2c()\" xml:onclick=\"TOK2d()\" width=\"1\"/></svg></p>",
    );
    clean_of(&b, &["TOK2"]);
    counted(&b, "event handler", 2);
}

#[test]
fn probe_s3_url_in_presentation_attributes_and_animations() {
    let b = read(
        "<p><svg><rect fill=\"url(javascript:TOK3())\" filter=\"url( 'javascript:TOK3b' )\" \
         width=\"1\"/><set attributeName=\"style\" to=\"fill:url(javascript:TOK3c)\"/>\
         <animate attributeName=\"fill\" values=\"red;url(javascript:TOK3d)\"/></svg></p>",
    );
    clean_of(&b, &["TOK3"]);
    let svg = one_svg(&b);
    assert!(svg.contains("<rect width=\"1\">"), "{svg}");
}

#[test]
fn probe_s4_script_address_in_the_second_href() {
    let b = read(
        "<p><svg><rect width=\"1\"/><a href=\"https://ok.example/\" \
         xlink:href=\"javascript:TOK4()\"><text>go</text></a></svg></p>",
    );
    clean_of(&b, &["TOK4"]);
    counted(&b, "event handler", 1);
}

#[test]
fn probe_s5_data_html_link() {
    let b = read(
        "<p><svg><rect width=\"1\"/><a href=\"data:text/html,&lt;script&gt;TOK5()&lt;/script&gt;\">\
         <text>d</text></a></svg></p>",
    );
    clean_of(&b, &["TOK5"]);
}

#[test]
fn probe_s6_foreign_object_html() {
    let b = read(
        "<p><svg><rect width=\"1\"/><foreignObject><div><script>TOK6()</script>\
         <iframe src=\"javascript:TOK6b()\"></iframe><img src=\"x.png\" onerror=\"TOK6c()\">\
         <a href=\"javascript:TOK6d()\">fo link</a> visible</div></foreignObject></svg></p>",
    );
    clean_of(&b, &["TOK6"]);
    assert!(plain_text(&paragraph_inlines(&b)).contains("visible"));
}

#[test]
fn probe_s7_svg_inside_foreign_object() {
    let b = read(
        "<p><svg><rect width=\"1\"/><foreignObject><svg onload=\"TOK7()\"><script>TOK7b()\
         </script><circle r=\"1\"/></svg></foreignObject></svg></p>",
    );
    clean_of(&b, &["TOK7"]);
    assert_eq!(b.assets.len(), 2);
}

#[test]
fn probe_s8_cdata_comments_and_instructions() {
    let b = read(
        "<p><svg><style><![CDATA[@import url(TOK8.css);]]></style><style><!-- x -->\
         @imp/**/ort 'TOK8b.css';</style><rect width=\"1\"/><!-- TOK8c --><?pi TOK8d?>\
         <text><![CDATA[<script>TOK8e</script>]]></text></svg></p>",
    );
    clean_of(&b, &["TOK8.", "TOK8b", "TOK8c", "TOK8d"]);
    // Drawn text stays text: escaped in the file, never an element.
    let svg = one_svg(&b);
    assert!(!svg.contains("<script"), "{svg}");
}

#[test]
fn probe_s9_handler_and_listener() {
    let b = read(
        "<p><svg><rect width=\"1\"/><handler type=\"application/ecmascript\">TOK9()</handler>\
         <listener event=\"click\" handler=\"#h\"/></svg></p>",
    );
    clean_of(&b, &["TOK9"]);
    let svg = one_svg(&b);
    assert!(
        !svg.contains("handler") && !svg.contains("listener"),
        "{svg}"
    );
    counted(&b, "event handler", 2);
}

#[test]
fn probe_s10_animations_of_addresses_and_handlers() {
    let b = read(
        "<p><svg><a href=\"#r\"><rect id=\"r\" width=\"1\"/>\
         <animate attributeName=\"xlink:href\" values=\"javascript:TOK10()\"/>\
         <animate attributeName=\" HREF \" values=\"0;javascript:TOK10b()\"/>\
         <set attributeName=\"ONCLICK\" to=\"TOK10c\"/>\
         <set attributeName=\"xlink:onclick\" to=\"TOK10e\"/></a></svg></p>",
    );
    clean_of(&b, &["TOK10"]);
    counted(&b, "event handler", 4);
}

#[test]
fn probe_s11_use_addresses_behind_entities() {
    let b = read(
        "<p><svg><rect width=\"1\"/><use href=\"&#x6A;avascript:TOK11()\"/>\
         <use xlink:href=\"vbscript:TOK11b\"/><use href=\"data:image/svg+xml,TOK11c\"/></svg></p>",
    );
    clean_of(&b, &["TOK11"]);
    counted(&b, "event handler", 2);
    counted(&b, "outside the picture", 1);
}

#[test]
fn probe_s12_single_image_with_a_script_address() {
    let b = read("<p><svg aria-label=\"L\"><image href=\"javascript:TOK12()\"/></svg></p>");
    clean_of(&b, &["TOK12"]);
}

/// SVG bytes with an event handler and a script, as a `data:` URL.
fn svg_url() -> String {
    format!(
        "data:image/svg+xml;base64,{}",
        b64(
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"TOK13()\"><script>TOK13b()\
              </script><rect width=\"5\" height=\"5\"/></svg>"
        )
    )
}

/// The asset of cleaned SVG bytes: the shape kept, the script and handler left out and
/// counted.
fn cleaned_svg_asset(b: &Body) {
    clean_of(b, &["TOK13"]);
    let svg = one_svg(b);
    assert!(
        svg.contains("<rect width=\"5\" height=\"5\"></rect>"),
        "{svg}"
    );
    counted(b, "event handler", 2);
}

#[test]
fn probe_s13_svg_bytes_in_a_single_svg_image() {
    let b = read(&format!(
        "<p><svg aria-label=\"L\"><image href=\"{}\"/></svg></p>",
        svg_url()
    ));
    cleaned_svg_asset(&b);
}

#[test]
fn probe_s14_svg_bytes_in_an_object() {
    let b = read(&format!(
        "<p><object type=\"image/svg+xml\" data=\"{}\">fb</object></p>",
        svg_url()
    ));
    cleaned_svg_asset(&b);
}

#[test]
fn probe_s15_svg_bytes_in_an_img_and_a_poster() {
    let b = read(&format!("<p><img alt=\"i\" src=\"{}\"></p>", svg_url()));
    cleaned_svg_asset(&b);
    let b = read(&format!(
        "<video src=\"https://v.example/a.mp4\" poster=\"{}\"></video>",
        svg_url()
    ));
    cleaned_svg_asset(&b);
}

#[derive(Default)]
struct Parts(Vec<(&'static str, Vec<u8>)>);

impl PartResolver for Parts {
    fn resolve(&self, written: &str, _: &str) -> Result<PartRef<'_>, PartMiss> {
        let (name, bytes) = self
            .0
            .iter()
            .find(|(n, _)| *n == written)
            .ok_or(PartMiss::NotFound)?;
        Ok(PartRef {
            id: (*name).to_string(),
            media_type: "image/svg+xml".into(),
            charset: None,
            bytes,
            location: None,
        })
    }
}

#[test]
fn svg_bytes_in_a_part_are_cleaned() {
    let parts = Parts(vec![(
        "cid:pic",
        b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"TOK13()\">\
          <script>TOK13b()</script><rect width=\"5\" height=\"5\"/></svg>"
            .to_vec(),
    )]);
    let caps = Caps::default();
    let page = b"<p><img alt=\"p\" src=\"cid:pic\"></p>";
    let mut i = input(page, &caps);
    i.resolver = Some(&parts);
    let b = read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    );
    cleaned_svg_asset(&b);
    assert_eq!(b.used_parts, vec!["cid:pic".to_string()]);
}

#[test]
fn svg_bytes_that_do_not_parse_are_no_asset() {
    // Mismatched tags, and a file with no SVG namespace (a browser draws neither).
    for bytes in [
        &b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect></svg>"[..],
        &b"<svg><rect width=\"5\" height=\"5\"/></svg>"[..],
    ] {
        let b = read(&format!(
            "<p><img alt=\"Bad\" src=\"data:image/svg+xml;base64,{}\"></p>",
            b64(bytes)
        ));
        assert!(b.assets.is_empty(), "{:?}", b.assets);
        assert!(plain_text(&paragraph_inlines(&b)).contains("Bad"));
        let l = losses_with(&b, "not parse as an SVG file");
        assert_eq!(l.len(), 1, "{:?}", b.losses);
        assert!(l[0].what.starts_with("1 "), "{}", l[0].what);
    }
}

#[test]
fn svg_bytes_keep_a_raster_data_image_and_leave_out_other_addresses() {
    let inner = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><image href=\"{}\" width=\"4\"/>\
         <image href=\"https://evil.example/TOKREMOTE.png\"/><a href=\"https://evil.example/TOKA\">\
         <rect width=\"1\"/></a></svg>",
        png_url(4, 4)
    );
    let b = read(&format!(
        "<p><img alt=\"x\" src=\"data:image/svg+xml;base64,{}\"></p>",
        b64(inner.as_bytes())
    ));
    bytes_clean_of(&b, &["TOKREMOTE", "TOKA"]);
    let svg = one_svg(&b);
    assert!(svg.contains("href=\"data:image/png;base64,"), "{svg}");
}

#[test]
fn probe_s16_xml_base_is_left_out() {
    let b = read(
        "<p><svg><defs><circle id=\"c\" r=\"1\"/></defs><g xml:base=\"https://evil.example/TOK16.svg\">\
         <use href=\"#c\"/></g></svg></p>",
    );
    clean_of(&b, &["TOK16"]);
    let svg = one_svg(&b);
    assert!(svg.contains("<use href=\"#c\"></use>"), "{svg}");
    counted(&b, "may look different", 1);
}

#[test]
fn probe_s17_xhtml_upper_case_script() {
    let b = read_xhtml(
        "<p><svg:svg><svg:SCRIPT>TOK17()</svg:SCRIPT><svg:rect width=\"1\"/></svg:svg></p>",
    );
    clean_of(&b, &["TOK17"]);
    counted(&b, "event handler", 1);
}

#[test]
fn probe_s18_xhtml_style_inside_an_svg_style() {
    let b = read_xhtml(
        "<p><svg:svg><svg:style>rect{fill:red}<style>@import url(https://evil.example/TOK18.css); \
         rect{fill:url(javascript:TOK18b)}</style></svg:style><svg:rect width=\"1\"/></svg:svg></p>",
    );
    bytes_clean_of(&b, &["TOK18", "@import", "rect{fill"]);
}

#[test]
fn probe_s19_empty_script_link() {
    let b = read("<p><svg><rect width=\"1\"/><a href=\"javascript:TOK19()\"></a></svg></p>");
    clean_of(&b, &["TOK19"]);
    counted(&b, "event handler", 1);
}

#[test]
fn probe_s20_iframe_inside_svg() {
    let b = read(
        "<p><svg><rect width=\"1\"/><iframe srcdoc=\"&lt;script&gt;TOK20()&lt;/script&gt;\">\
         </iframe></svg></p>",
    );
    clean_of(&b, &["TOK20"]);
    assert!(!one_svg(&b).contains("iframe"));
    counted(&b, "may look different", 1);
}

#[test]
fn probe_s21_style_split_by_an_element() {
    let b =
        read("<p><svg><style>@imp<g></g>ort url(TOK21.css);</style><rect width=\"1\"/></svg></p>");
    clean_of(&b, &["TOK21"]);
}

#[test]
fn probe_s22_media_script_addresses() {
    let b = read(
        "<video src=\"javascript:TOK22()\" poster=\"javascript:TOK22b()\">\
         <source src=\"vbscript:TOK22c\"><track src=\"javascript:TOK22d\"></video>",
    );
    clean_of(&b, &["TOK22"]);
}

#[test]
fn probe_s23_xhtml_html_link_directly_in_svg() {
    let b = read_xhtml(
        "<p><svg:svg><svg:rect width=\"1\"/><a href=\"javascript:TOK23()\">x</a>\
         <svg:a xlink:href=\"java&#x09;script:TOK23b()\"><svg:text>t</svg:text></svg:a>\
         </svg:svg></p>",
    );
    clean_of(&b, &["TOK23"]);
    // The HTML link is left out of the file and counted.
    counted(&b, "may look different", 1);
}

#[test]
fn probe_s24_style_attribute_with_an_escape() {
    let b = read(
        "<p><svg><rect width=\"1\" style=\"fill:u&#x5c;72l(javascript:TOK24)\"/>\
         <rect width=\"1\" style=\"behavior:url(TOK24b.htc)\"/></svg></p>",
    );
    clean_of(&b, &["TOK24"]);
    counted(&b, "event handler", 2);
}

#[test]
fn probe_s25_html_inside_title_and_desc() {
    let b = read(
        "<p><svg><title>T<img src=x onerror=\"TOK25()\"></title><desc><b onclick=\"TOK25b()\">D</b>\
         <script>TOK25c</script></desc><rect width=\"1\"/></svg></p>",
    );
    clean_of(&b, &["TOK25"]);
    assert_eq!(b.assets[0].alt.as_deref(), Some("T"));
}

#[test]
fn only_listed_svg_names_are_written() {
    let b = read(
        "<p><svg viewBox=\"0 0 9 9\" class=\"icon\" data-x=\"1\" role=\"img\">\
         <defs><linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"red\"/></linearGradient>\
         <pattern id=\"p\"><circle r=\"1\"/></pattern></defs>\
         <rect fill=\"url(#g)\" stroke=\"url(#p)\" width=\"1\"/>\
         <rect fill=\"url(https://evil.example/TOKURL#g)\" width=\"2\"/>\
         <unknown-thing>TOKUNKNOWN</unknown-thing>\
         <animate attributeName=\"width\" values=\"1;2\" dur=\"1s\"/>\
         <animate attributeName=\"class\" values=\"a;TOKCLASS\"/>\
         <style>rect { fill: blue }</style></svg></p>",
    );
    let svg = one_svg(&b);
    bytes_clean_of(
        &b,
        &[
            "TOKURL",
            "TOKUNKNOWN",
            "TOKCLASS",
            "data-x",
            "class=",
            "role=",
        ],
    );
    assert!(svg.contains("viewBox=\"0 0 9 9\""), "{svg}");
    assert!(svg.contains("fill=\"url(#g)\" stroke=\"url(#p)\""), "{svg}");
    assert!(svg.contains("<animate attributeName=\"width\""), "{svg}");
    assert!(!svg.contains("<style"), "{svg}");
    // class, data-x, role, the outside url, the unknown element, the class animation and
    // the style element.
    counted(&b, "may look different", 7);
}

// Fix round 2 (re-review 1).

/// SVG bytes that start with a comment putting `ftyp` at offset 4.
fn ftyp_svg(brand: &str, tok: &str) -> Vec<u8> {
    format!(
        "<!--ftyp{brand}--><svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"{tok}()\">\
         <script>{tok}b()</script><rect width=\"5\" height=\"5\"/></svg>"
    )
    .into_bytes()
}

/// No raw SVG reaches an asset: any SVG asset is cleaned, and no other asset holds `<svg`.
fn no_raw_svg(b: &Body, tok: &str) {
    bytes_clean_of(b, &[tok]);
    for a in &b.assets {
        if a.mime != "image/svg+xml" {
            let blob = b.blobs.iter().find(|x| x.asset == a.id).expect("blob");
            assert!(
                !String::from_utf8_lossy(&blob.bytes).contains("<svg"),
                "{} holds svg",
                a.mime
            );
        }
    }
}

#[test]
fn probe_q1_svg_bytes_that_look_like_avif_are_cleaned() {
    let b = read(&format!(
        "<p><img alt=\"q\" src=\"data:image/svg+xml;base64,{}\"></p>",
        b64(&ftyp_svg("avif", "TOKS1"))
    ));
    no_raw_svg(&b, "TOKS1");
    assert!(
        b.assets.iter().all(|a| a.mime == "image/svg+xml"),
        "{:?}",
        b.assets
    );
}

#[test]
fn probe_q2_svg_parts_that_look_like_avif_or_mp4_are_never_raw() {
    let parts = Parts(vec![
        ("cid:pic", ftyp_svg("avif", "TOKS2")),
        ("cid:vid", ftyp_svg("isom", "TOKS2c")),
    ]);
    let caps = Caps::default();
    let page = b"<p><img alt=\"p\" src=\"cid:pic\"></p><video src=\"cid:vid\"></video>";
    let mut i = input(page, &caps);
    i.resolver = Some(&parts);
    let b = read_body(
        &i,
        &mut BodyState::default(),
        &Budget::new(Limits::default()),
    );
    no_raw_svg(&b, "TOKS2");
    assert!(
        !b.assets.iter().any(|a| a.mime.starts_with("video/")),
        "{:?}",
        b.assets
    );
}

#[test]
fn probe_q3_svg_bytes_as_video_or_audio_are_no_media_asset() {
    let b = read(&format!(
        "<video src=\"data:image/svg+xml;base64,{0}\"></video>\
         <audio src=\"data:video/mp4;base64,{0}\"></audio>",
        b64(&ftyp_svg("isom", "TOKS3"))
    ));
    no_raw_svg(&b, "TOKS3");
    assert!(b.assets.is_empty(), "{:?}", b.assets);
}

/// A box-format header: an `ftyp` box of `size` bytes with this brand.
fn ftyp(size: u32, brand: &[u8; 4]) -> Vec<u8> {
    let mut v = size.to_be_bytes().to_vec();
    v.extend(b"ftyp");
    v.extend(brand);
    v.extend(0u32.to_be_bytes());
    v.resize(size.max(16) as usize, 0);
    v
}

#[test]
fn a_box_format_file_needs_a_sane_first_ftyp_box_both_ways() {
    let pic = |bytes: &[u8]| {
        read(&format!(
            "<p><img alt=\"a\" src=\"data:image/avif;base64,{}\"></p>",
            b64(bytes)
        ))
    };
    assert_eq!(pic(&ftyp(4096, b"avif")).assets[0].mime, "image/avif");
    assert!(pic(&ftyp(4100, b"avif")).assets.is_empty());
    assert!(pic(&ftyp(18, b"avif")).assets.is_empty());
    let vid = |bytes: &[u8]| {
        read(&format!(
            "<video src=\"data:video/mp4;base64,{}\"></video>",
            b64(bytes)
        ))
    };
    assert_eq!(vid(&ftyp(4096, b"isom")).assets[0].mime, "video/mp4");
    assert!(vid(&ftyp(4100, b"isom")).assets.is_empty());
}

/// The size of the first box must not turn a box-format file into something else. 256 bytes
/// start as an icon directory does (0, 0, 1, 0).
#[test]
fn a_box_format_file_is_no_icon_whatever_its_first_box_size() {
    box_sizes(256);
}

/// 60 bytes start as `<` in UTF-32 does (0, 0, 0, 0x3c).
#[test]
fn a_box_format_file_is_no_utf32_text_whatever_its_first_box_size() {
    box_sizes(60);
}

/// An SVG in UTF-32 without a byte order mark starts with the same 4 bytes and stays text: it
/// is no picture and no media file.
#[test]
fn an_svg_in_utf32_without_a_mark_is_no_asset() {
    let svg: Vec<u8> = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>"
        .chars()
        .flat_map(|c| u32::from(c).to_be_bytes())
        .collect();
    let url = format!("data:;base64,{}", b64(&svg));
    let b = read(&format!("<img src=\"{url}\"><video src=\"{url}\"></video>"));
    assert!(b.assets.is_empty() && b.blobs.is_empty(), "{:?}", b.assets);
}

fn box_sizes(size: u32) {
    let asset = |tag: &str, brand: &[u8; 4]| {
        let html = format!(
            "<{tag} src=\"data:;base64,{}\"></{tag}>",
            b64(&ftyp(size, brand))
        );
        read(&html).assets.first().map(|a| a.mime.clone())
    };
    assert_eq!(asset("img", b"avif").as_deref(), Some("image/avif"));
    assert_eq!(asset("img", b"isom"), None);
    assert_eq!(asset("img", b"qt  "), None);
    assert_eq!(asset("video", b"isom").as_deref(), Some("video/mp4"));
    assert_eq!(asset("video", b"qt  ").as_deref(), Some("video/quicktime"));
}

/// One drawing with `attr="value"` on a rect: the value's token gone and counted.
fn value_left_out(attr: &str, value: &str, tok: &str) {
    let b = read(&format!(
        "<p><svg><rect width=\"1\" {attr}=\"{value}\"/></svg></p>"
    ));
    clean_of(&b, &[tok]);
    counted(&b, "may look different", 1);
}

#[test]
fn image_set_is_left_out() {
    value_left_out(
        "mask",
        "image-set(https://evil.example/TOKF1.png 1x)",
        "TOKF1",
    );
}

#[test]
fn webkit_image_set_is_left_out() {
    value_left_out(
        "fill",
        "-webkit-image-set(https://evil.example/TOKF2.png 1x)",
        "TOKF2",
    );
}

#[test]
fn image_function_is_left_out() {
    value_left_out("stroke", "image(https://evil.example/TOKF3.png)", "TOKF3");
}

#[test]
fn cross_fade_is_left_out() {
    value_left_out(
        "filter",
        "cross-fade(50% https://evil.example/TOKF4.png)",
        "TOKF4",
    );
}

#[test]
fn src_function_is_left_out() {
    value_left_out(
        "marker-start",
        "src(https://evil.example/TOKF5.svg)",
        "TOKF5",
    );
}

#[test]
fn a_quoted_string_is_left_out() {
    value_left_out("font-family", "&#39;TOKF6&#39;, serif", "TOKF6");
    value_left_out("mask", "image-set(&quot;TOKF7.png&quot; 1x)", "TOKF7");
}

#[test]
fn string_image_functions_in_animations_are_left_out() {
    let b = read(
        "<p><svg><rect width=\"1\"/><set attributeName=\"fill\" to=\"image-set(TOKQ4a 1x)\"/>\
         <animate attributeName=\"stroke\" values=\"red;image(TOKQ4b)\"/></svg></p>",
    );
    clean_of(&b, &["TOKQ4"]);
    counted(&b, "may look different", 2);
}

#[test]
fn listed_functions_are_kept() {
    let b = read(
        "<p><svg><defs><linearGradient id=\"g\"/></defs><rect width=\"1\" fill=\"url(#g)\" \
         stroke=\"rgb(1, 2, 3)\" stop-color=\"hsla(1, 2%, 3%, 0.5)\" \
         transform=\"rotate(45) translate(1 2) scale(2) matrix(1 0 0 1 0 0) skewX(3)\"/></svg></p>",
    );
    let svg = one_svg(&b);
    for v in [
        "fill=\"url(#g)\"",
        "stroke=\"rgb(1, 2, 3)\"",
        "stop-color=\"hsla(1, 2%, 3%, 0.5)\"",
        "transform=\"rotate(45) translate(1 2) scale(2) matrix(1 0 0 1 0 0) skewX(3)\"",
    ] {
        assert!(svg.contains(v), "{v} in {svg}");
    }
    assert!(
        losses_with(&b, "may look different").is_empty(),
        "{:?}",
        b.losses
    );
}

#[test]
fn only_c0_and_space_are_trimmed_from_an_address() {
    // U+00A0 and U+3000 are no white space to a URL parser: a relative address, not `#c`.
    let b = read(
        "<p><svg><defs><circle id=\"c\" r=\"1\"/></defs><rect width=\"1\"/>\
         <use href=\"\u{a0}#c\"/><use xlink:href=\"\u{3000}#c\"/><use href=\" #c \"/></svg></p>",
    );
    let svg = one_svg(&b);
    assert!(
        !svg.contains('\u{a0}') && !svg.contains('\u{3000}'),
        "{svg}"
    );
    // A space is trimmed: the address is written without it.
    assert!(svg.contains("<use href=\"#c\"></use>"), "{svg}");
    assert_eq!(svg.matches("<use").count(), 3, "{svg}");
    // In a file the page carries, a raster data: picture behind U+00A0 is left out, counted.
    let inner = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\"/>\
         <image href=\"\u{a0}{}\"/></svg>",
        png_url(4, 4)
    );
    let b = read(&format!(
        "<p><img alt=\"x\" src=\"data:image/svg+xml;base64,{}\"></p>",
        b64(inner.as_bytes())
    ));
    let svg = one_svg(&b);
    assert!(!svg.contains("data:image/png"), "{svg}");
    counted(&b, "outside the picture", 1);
}

#[test]
fn script_links_in_defs_and_hidden_groups_are_counted() {
    let b = read(
        "<p><svg><rect width=\"1\"/><defs><a href=\"javascript:TOKD1()\"><text>a</text></a></defs>\
         <g display=\"none\"><a href=\"vbscript:TOKD2\"><text>b</text></a></g></svg></p>",
    );
    clean_of(&b, &["TOKD"]);
    counted(&b, "event handler", 2);
}

#[test]
fn an_object_with_a_script_address_is_counted() {
    let b = read("<p><object type=\"image/png\" data=\"javascript:TOKO()\">The chart</object></p>");
    clean_of(&b, &["TOKO"]);
    let l = one_loss(&b, "object element", LossReason::NotImplemented);
    assert!(l.what.starts_with("1 "), "{}", l.what);
}

#[test]
fn an_xml_stylesheet_instruction_in_a_file_is_counted() {
    // Before the root and inside it.
    for inner in [
        "<?xml version=\"1.0\"?><?xml-stylesheet href=\"https://evil.example/TOKPI.css\"?>\
         <svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\"/></svg>",
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><?xml-stylesheet href=\"TOKPI2.css\"?>\
         <?other x?><rect width=\"1\"/></svg>",
    ] {
        let b = read(&format!(
            "<p><img alt=\"x\" src=\"data:image/svg+xml;base64,{}\"></p>",
            b64(inner.as_bytes())
        ));
        clean_of(&b, &["TOKPI"]);
        counted(&b, "may look different", 1);
    }
}

#[test]
fn a_file_over_the_svg_limit_is_a_limit_loss_both_ways() {
    let inner = "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\"/></svg>";
    let page = format!(
        "<p><img alt=\"x\" src=\"data:image/svg+xml;base64,{}\"></p>",
        b64(inner.as_bytes())
    );
    let size = one_svg(&read(&page)).len();
    let at = |max: usize| {
        read_with(
            &page,
            &Caps {
                max_svg_bytes: max,
                ..Caps::default()
            },
        )
    };
    let fits = at(size);
    assert_eq!(fits.assets.len(), 1);
    let over = at(size - 1);
    assert!(over.assets.is_empty());
    let l = one_loss(&over, "SVG bytes", LossReason::Limit);
    assert!(l.what.starts_with("1 "), "{}", l.what);
    assert!(losses_with(&over, "do not parse").is_empty());
}

#[test]
fn a_file_cut_by_a_parse_cap_is_a_limit_loss() {
    let inner = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\">{}<rect width=\"1\"/>{}</svg>",
        "<g>".repeat(400),
        "</g>".repeat(400)
    );
    let b = read(&format!(
        "<p><img alt=\"x\" src=\"data:image/svg+xml;base64,{}\"></p>",
        b64(inner.as_bytes())
    ));
    assert!(b.assets.is_empty());
    assert!(losses_with(&b, "do not parse").is_empty(), "{:?}", b.losses);
    let l = one_loss(&b, "depth", LossReason::Limit);
    assert!(l.what.starts_with("1 "), "{}", l.what);
}

#[test]
fn noncharacters_are_replaced_so_the_file_is_well_formed() {
    let b = read("<p><svg><rect width=\"1\"/><text>a\u{fffe}b\u{ffff}c</text></svg></p>");
    let svg = one_svg(&b);
    assert!(
        !svg.contains('\u{fffe}') && !svg.contains('\u{ffff}'),
        "{svg}"
    );
    let file = htmlparts::clean_svg(svg.as_bytes(), &Caps::default(), &mut || true);
    assert!(!file.unreadable, "{file:?}");
    assert!(file.markup.is_some());
}

#[test]
fn a_link_with_no_text_adds_no_drawn_text() {
    let b = read("<h1>T</h1><p><svg><a href=\"#r\"><rect id=\"r\" width=\"1\"/></a></svg></p>");
    let all = plain_text(&paragraph_inlines(&b));
    assert!(!all.contains("Text in the picture"), "{all}");
    assert!(!all.contains("#r"), "{all}");
}

// Fix round 3 (re-review 2).

/// The SVG with a handler and a script, as UTF-16LE or UTF-32LE with a byte order mark.
fn wide_svg(width: usize) -> Vec<u8> {
    let text = "<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"TOKW()\"><script>TOKWb()\
                </script><rect width=\"5\" height=\"5\"/></svg>";
    let mut v = if width == 2 {
        vec![0xff, 0xfe]
    } else {
        vec![0xff, 0xfe, 0, 0]
    };
    for c in text.chars() {
        let u = c as u32;
        v.extend(&u.to_le_bytes()[..width]);
    }
    v
}

fn media_asset(kind: &str, declared: &str, bytes: &[u8]) -> Body {
    read(&format!(
        "<{kind} src=\"data:{declared};base64,{}\"></{kind}>",
        b64(bytes)
    ))
}

/// A UTF-16LE SVG that is also two MPEG frames: the mark `FF FE` and a space read as a Layer I
/// header of 68 bytes, and U+FEFF and a space in a comment at byte 68 as the second.
fn wide_mpeg_polyglot() -> Vec<u8> {
    let mut text = String::from(" <!--");
    while text.chars().count() < 33 {
        text.push('x');
    }
    text.push('\u{feff}');
    text.push_str(
        " --><svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"TOKP()\">\
                   <rect width=\"5\" height=\"5\"/></svg>",
    );
    let mut v = vec![0xff, 0xfe];
    for u in text.encode_utf16() {
        v.extend(u.to_le_bytes());
    }
    assert_eq!(&v[68..72], &[0xff, 0xfe, 0x20, 0x00]);
    v
}

#[test]
fn a_wide_svg_that_also_reads_as_mpeg_frames_is_no_media_asset() {
    let b = media_asset("audio", "audio/mpeg", &wide_mpeg_polyglot());
    assert!(b.assets.is_empty(), "{:?}", b.assets);
}

#[test]
fn wide_svg_with_a_byte_order_mark_is_never_a_media_asset() {
    for width in [2, 4] {
        for (kind, declared) in [("audio", "audio/mpeg"), ("video", "video/mp4")] {
            let b = media_asset(kind, declared, &wide_svg(width));
            assert!(b.assets.is_empty(), "{width} {kind}: {:?}", b.assets);
        }
        let b = read(&format!(
            "<p><img alt=\"w\" src=\"data:image/svg+xml;base64,{}\"></p>",
            b64(&wide_svg(width))
        ));
        assert!(b.assets.is_empty(), "{:?}", b.assets);
    }
}

/// One MPEG-1 Layer III frame: header `FF FB 90 64` (128 kbit/s, 44.1 kHz), 417 bytes.
fn mp3_frame() -> Vec<u8> {
    let mut v = vec![0xff, 0xfb, 0x90, 0x64];
    v.resize(417, 0);
    v
}

/// An ADTS AAC frame of 16 bytes (44.1 kHz).
fn adts_frame() -> Vec<u8> {
    let mut v = vec![0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc];
    v.resize(16, 0);
    v
}

fn audio_mime(bytes: &[u8]) -> Option<String> {
    let b = media_asset("audio", "audio/mpeg", bytes);
    b.assets.first().map(|a| a.mime.clone())
}

#[test]
fn mpeg_audio_needs_two_frames_or_a_tag_and_a_frame() {
    let pair = [mp3_frame(), mp3_frame()].concat();
    assert_eq!(audio_mime(&pair).as_deref(), Some("audio/mpeg"));
    // One frame alone, a reserved bitrate, a reserved sample rate: no asset.
    assert_eq!(audio_mime(&mp3_frame()), None);
    let mut bad = pair.clone();
    bad[2] = 0xf0;
    bad[419] = 0xf0;
    assert_eq!(audio_mime(&bad), None);
    let mut bad = pair.clone();
    bad[2] = 0x9c;
    bad[419] = 0x9c;
    assert_eq!(audio_mime(&bad), None);
    // An ID3 tag, then a frame.
    let mut tagged = b"ID3\x03\x00\x00\x00\x00\x00\x0a".to_vec();
    tagged.extend([0u8; 10]);
    tagged.extend(mp3_frame());
    assert_eq!(audio_mime(&tagged).as_deref(), Some("audio/mpeg"));
    let mut tag_only = b"ID3\x03\x00\x00\x00\x00\x00\x0a".to_vec();
    tag_only.extend([0u8; 10]);
    tag_only.extend(b"<svg>");
    assert_eq!(audio_mime(&tag_only), None);
    // ADTS: two frames, both ways.
    let pair = [adts_frame(), adts_frame()].concat();
    assert_eq!(audio_mime(&pair).as_deref(), Some("audio/aac"));
    assert_eq!(audio_mime(&adts_frame()), None);
}

#[test]
fn other_media_containers_are_checked_both_ways() {
    // Ogg: version 0 and a whole page header.
    let mut ogg = b"OggS\x00\x02".to_vec();
    ogg.extend([0u8; 20]);
    ogg.push(1);
    ogg.push(3);
    ogg.extend([0u8; 3]);
    assert_eq!(audio_mime(&ogg).as_deref(), Some("audio/ogg"));
    let mut bad = ogg.clone();
    bad[4] = 1;
    assert_eq!(audio_mime(&bad), None);
    // FLAC: a STREAMINFO block of 34 bytes first.
    let mut flac = b"fLaC\x80\x00\x00\x22".to_vec();
    flac.extend([0u8; 34]);
    assert_eq!(audio_mime(&flac).as_deref(), Some("audio/flac"));
    let mut bad = flac.clone();
    bad[7] = 0x10;
    assert_eq!(audio_mime(&bad), None);
    // WAV: a fmt chunk first.
    let mut wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec();
    wav.extend([0u8; 16]);
    assert_eq!(audio_mime(&wav).as_deref(), Some("audio/wav"));
    let mut bad = wav.clone();
    bad[12..16].copy_from_slice(b"data");
    assert_eq!(audio_mime(&bad), None);
    // WebM: an EBML header that names its document type.
    let webm = b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm".to_vec();
    assert_eq!(audio_mime(&webm).as_deref(), Some("audio/webm"));
    let bad = b"\x1a\x45\xdf\xa3\x88\x42\x86\x81\x01\x42\xf7\x81\x01".to_vec();
    assert_eq!(audio_mime(&bad), None);
}

#[test]
fn the_ftyp_lower_bound_is_sixteen_bytes() {
    let pic = |bytes: &[u8]| {
        read(&format!(
            "<p><img alt=\"a\" src=\"data:image/avif;base64,{}\"></p>",
            b64(bytes)
        ))
    };
    assert_eq!(pic(&ftyp(16, b"avif")).assets[0].mime, "image/avif");
    assert!(pic(&ftyp(12, b"avif")).assets.is_empty());
}

#[test]
fn links_in_title_and_desc_are_counted() {
    let b = read_xhtml(
        "<p><svg:svg><svg:title>T<svg:a xlink:href=\"javascript:TOKT()\">x</svg:a></svg:title>\
         <svg:desc>D<svg:a xlink:href=\"vbscript:TOKD\">y</svg:a></svg:desc>\
         <svg:rect width=\"1\"/></svg:svg></p>",
    );
    clean_of(&b, &["TOKT", "TOKD"]);
    counted(&b, "event handler", 2);
}

/// Pin: no accepted media file starts with white space or `<`. Every media type is read by
/// its own leading signature, so text (an SVG, an HTML page, a script) that is also a media
/// file by a later signature never becomes a media asset. Each sample is accepted as it
/// stands; with a white space or `<` before it, or in place of its first byte, it is not.
#[test]
fn no_accepted_media_file_starts_with_white_space_or_a_tag() {
    let mut ogg = b"OggS\x00\x02".to_vec();
    ogg.extend([0u8; 20]);
    ogg.extend([1, 3, 0, 0, 0]);
    let mut flac = b"fLaC\x80\x00\x00\x22".to_vec();
    flac.extend([0u8; 34]);
    let mut wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00".to_vec();
    wav.extend([0u8; 16]);
    let mut tagged = b"ID3\x03\x00\x00\x00\x00\x00\x0a".to_vec();
    tagged.extend([0u8; 10]);
    tagged.extend(mp3_frame());
    let samples: Vec<(&str, Vec<u8>)> = vec![
        ("audio", [mp3_frame(), mp3_frame()].concat()),
        ("audio", tagged),
        ("audio", [adts_frame(), adts_frame()].concat()),
        ("audio", ogg.clone()),
        ("video", ogg),
        ("audio", flac),
        ("audio", wav),
        ("video", b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm".to_vec()),
        ("video", ftyp(24, b"isom")),
        ("audio", ftyp(24, b"M4A ")),
    ];
    let accepted =
        |kind: &str, bytes: &[u8]| !media_asset(kind, "video/mp4", bytes).assets.is_empty();
    let track = |bytes: &[u8]| {
        !read(&format!(
            "<video src=\"https://v.example/a.mp4\"><track src=\"data:text/vtt;base64,{}\"></video>",
            b64(bytes)
        ))
        .assets
        .is_empty()
    };
    let vtt = b"WEBVTT\n\n00:00.000 --> 00:01.000\nHi\n".to_vec();
    assert!(track(&vtt), "the caption sample is accepted");
    for (kind, bytes) in &samples {
        assert!(accepted(kind, bytes), "{kind} sample {:02x?}", &bytes[..8]);
    }
    for lead in [b' ', b'\t', b'\n', b'\r', 0x0c, b'<'] {
        for (kind, bytes) in &samples {
            let before = [&[lead][..], bytes].concat();
            let mut instead = bytes.clone();
            instead[0] = lead;
            for b in [&before, &instead] {
                assert!(
                    !accepted("audio", b) && !accepted("video", b),
                    "{lead:#x} {kind}"
                );
            }
        }
        assert!(!track(&[&[lead][..], &vtt].concat()), "{lead:#x} vtt");
    }
}

/// What the losses say of an SVG file with an internal subset and of one that does not parse.
const SUBSET: &str = "an internal subset";
const NO_PARSE: &str = "not parse as an SVG file";

/// A page with these SVG files as `data:` pictures.
fn page_of(files: &[&[u8]]) -> Body {
    let mut html = String::from("<p>");
    for f in files {
        html.push_str(&format!(
            "<img alt=\"a\" src=\"data:image/svg+xml;base64,{}\">",
            b64(f)
        ));
    }
    read(&(html + "</p>"))
}

/// An SVG file with a doctype whose internal subset names entities, as drawing programs write
/// it, is a sound file. The XML parser does not read such a subset yet, so the loss says that
/// and not that the file is damaged, and nothing is written uncleaned.
#[test]
fn an_svg_with_an_internal_subset_is_named_as_svg_in_its_loss() {
    for xmlns in ["http://www.w3.org/2000/svg", "&ns_svg;"] {
        let svg = format!(
            "<?xml version=\"1.0\"?><!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \
             \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\" [ <!ENTITY ns_svg \
             \"http://www.w3.org/2000/svg\"> ]><svg xmlns=\"{xmlns}\"><rect width=\"1\"/></svg>"
        );
        let b = page_of(&[svg.as_bytes()]);
        assert!(b.assets.is_empty() && b.blobs.is_empty());
        let l = one_loss(&b, SUBSET, LossReason::Unsupported);
        assert!(l.what.starts_with("1 SVG picture has "), "{}", l.what);
        assert!(losses_with(&b, NO_PARSE).is_empty(), "{:?}", b.losses);
    }
}

/// The reading ends at the subset, so a file that is broken behind it is reported by the subset
/// alone. What was checked and failed is said: bytes that are not UTF-8, and a file without a
/// subset (a bracket in an identifier or a comment is none).
#[test]
fn only_an_unread_subset_is_reported_as_one() {
    const NS: &str = "xmlns=\"http://www.w3.org/2000/svg\"";
    let behind = format!("<!DOCTYPE svg [<!ENTITY a \"b\">]><svg {NS}><rect></svg>");
    let b = page_of(&[behind.as_bytes()]);
    one_loss(&b, SUBSET, LossReason::Unsupported);
    assert!(losses_with(&b, NO_PARSE).is_empty(), "{:?}", b.losses);

    let mut latin1 = format!("<!DOCTYPE svg [<!ENTITY a \"b\">]><svg {NS}>").into_bytes();
    latin1.extend(b"<text>\xe9</text></svg>");
    for bytes in [
        latin1,
        format!("<svg {NS}><rect></svg>").into_bytes(),
        format!("<!DOCTYPE svg><svg {NS}><rect></svg>").into_bytes(),
        format!("<!DOCTYPE svg SYSTEM \"a[b]\"><svg {NS}><rect></svg>").into_bytes(),
        format!("<!-- [x] --><!DOCTYPE svg><svg {NS}><rect></svg>").into_bytes(),
    ] {
        let b = page_of(&[&bytes]);
        one_loss(&b, NO_PARSE, LossReason::Damaged);
        assert!(losses_with(&b, SUBSET).is_empty(), "{:?}", b.losses);
    }
}

/// Files of both kinds on one page are counted apart, each loss at its own first picture.
#[test]
fn unread_subsets_and_broken_svgs_are_counted_apart() {
    const NS: &str = "xmlns=\"http://www.w3.org/2000/svg\"";
    let subset = |n: u32| format!("<!DOCTYPE svg [<!ENTITY a \"{n}\">]><svg {NS}/>");
    let broken = |n: u32| format!("<svg {NS}><rect width=\"{n}\"></svg>");
    let files = [broken(1), subset(1), subset(2), broken(2), subset(3)];
    let b = page_of(&files.each_ref().map(|f| f.as_bytes()));
    assert!(b.assets.is_empty() && b.blobs.is_empty());
    let subsets = one_loss(&b, SUBSET, LossReason::Unsupported);
    let damaged = one_loss(&b, NO_PARSE, LossReason::Damaged);
    assert!(
        subsets.what.starts_with("3 SVG pictures have "),
        "{subsets:?}"
    );
    assert!(
        damaged.what.starts_with("2 SVG pictures do "),
        "{damaged:?}"
    );
    assert_eq!(damaged.location, "picture 1");
    assert_eq!(subsets.location, "picture 2");
}

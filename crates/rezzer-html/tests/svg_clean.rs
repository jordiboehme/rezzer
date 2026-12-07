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
    counted(&b, "event handlers", 1);
}

#[test]
fn probe_s2_prefixed_event_attributes() {
    let b = read_xhtml(
        "<p><svg:svg><svg:rect xlink:onclick=\"TOK2()\" ev:onclick=\"TOK2b()\" \
         width=\"1\"/></svg:svg></p>",
    );
    clean_of(&b, &["TOK2"]);
    counted(&b, "event handlers", 2);
    let b = read(
        "<p><svg><rect xlink:onclick=\"TOK2c()\" xml:onclick=\"TOK2d()\" width=\"1\"/></svg></p>",
    );
    clean_of(&b, &["TOK2"]);
    counted(&b, "event handlers", 2);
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
    counted(&b, "event handlers", 1);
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
    counted(&b, "event handlers", 2);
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
    counted(&b, "event handlers", 4);
}

#[test]
fn probe_s11_use_addresses_behind_entities() {
    let b = read(
        "<p><svg><rect width=\"1\"/><use href=\"&#x6A;avascript:TOK11()\"/>\
         <use xlink:href=\"vbscript:TOK11b\"/><use href=\"data:image/svg+xml,TOK11c\"/></svg></p>",
    );
    clean_of(&b, &["TOK11"]);
    counted(&b, "event handlers", 2);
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
    counted(b, "event handlers", 2);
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
        let l = losses_with(&b, "do not parse");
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
    counted(&b, "event handlers", 1);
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
    counted(&b, "event handlers", 1);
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
    counted(&b, "event handlers", 2);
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
